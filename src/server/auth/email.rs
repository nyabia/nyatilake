use super::{db, error, request::MemberMutation, Admission};
use crate::{
    contracts::auth::{
        CaptchaProof, EmailCapabilities, EmailProof, EmailSettings, SIGNUP_EMAIL_ERROR,
    },
    server::{config, config::bare_address},
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use lettre::{message::Mailbox, AsyncTransport, Message};
use proofs::{Purpose, Scope, Verified};
use tokio::sync::{Semaphore, SemaphorePermit};

mod member;
mod proofs;
mod recovery;

pub(crate) use member::{begin_binding, finish_binding, remove_binding};
pub(super) use proofs::cleanup;
pub(crate) use proofs::invalidate_account;
pub(crate) use recovery::{forgot_password, reset_password};

diesel::table! {
    account_verified_emails (account_id) {
        account_id -> Text,
        address -> Text,
        address_key -> Text,
    }
}
use account_verified_emails as emails;

static SMTP_JOBS: Semaphore = Semaphore::const_new(4);

pub(crate) fn capabilities() -> EmailCapabilities {
    EmailCapabilities {
        enabled: config().smtp.mailer().is_some(),
        signup_required: config().signup_email_required,
    }
}

pub(crate) async fn settings(account_id: &str) -> Result<EmailSettings, ServerFnError> {
    let mut conn = db::connection().await?;
    let address = emails::table
        .find(account_id)
        .select(emails::address)
        .first::<String>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?;
    let authenticator = super::authenticator::is_enabled(&mut conn, account_id)
        .await
        .map_err(db::internal)?;
    Ok(EmailSettings {
        enabled: capabilities().enabled,
        address,
        authenticator,
    })
}

pub(crate) async fn begin_signup_email(
    username: String,
    address: String,
    invitation: Option<String>,
    captcha: Option<CaptchaProof>,
) -> Result<String, ServerFnError> {
    let username = super::normalized_signup_username(&username)?;
    let invitation = super::signup_invitation_hash(invitation)?;
    if !capabilities().signup_required || super::signup_bootstrap(invitation.as_deref()).await? {
        return Err(error(409, "현재 가입에는 메일 확인이 필요하지 않습니다."));
    }
    {
        let mut conn = db::connection().await?;
        check_signup_username(&mut conn, &username).await?;
    }
    let recipient = recipient(&address)?;
    let admission = Admission::prepare(captcha).await?;
    let permit = mail_permit()?;
    let captcha_revision = match &admission {
        Admission::Verified(revision) => Some(revision.as_str()),
        _ => None,
    };
    let mut conn = db::connection().await?;
    let scope = Scope::Signup {
        username: &username,
        invitation: invitation.as_deref(),
    };
    let id = proofs::new_id();
    let code = conn
        .transaction(async |conn| {
            proofs::issue(conn, &id, scope, recipient, captcha_revision).await
        })
        .await
        .map_err(|err| err.0)?;
    drop(conn);
    send(Purpose::Signup, recipient, &code, permit).await?;
    Ok(id)
}

async fn check_signup_username(
    conn: &mut AsyncPgConnection,
    username: &str,
) -> Result<(), ServerFnError> {
    use super::accounts;

    let taken: bool = diesel::select(diesel::dsl::exists(
        accounts::table
            .filter(accounts::host.is_null())
            .filter(accounts::username.eq(username)),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)?;
    if taken {
        return Err(super::username_unavailable());
    }
    Ok(())
}

pub(super) async fn delete_verified_email(
    conn: &mut AsyncPgConnection,
    account: &str,
) -> QueryResult<()> {
    diesel::delete(emails::table.find(account))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) struct SignupVerification(Verified);

pub(super) async fn signup_verification(
    username: &str,
    invitation: Option<&str>,
    proof: Option<EmailProof>,
) -> Result<SignupVerification, ServerFnError> {
    let scope = Scope::Signup {
        username,
        invitation,
    };
    let proof = proof.ok_or_else(|| {
        signup_email_error(error(400, "가입하려면 메일 확인 코드를 입력해 주세요."))
    })?;
    proofs::verify(Purpose::Signup, Some(scope), proof)
        .await
        .map(SignupVerification)
        .map_err(signup_email_error)
}

impl SignupVerification {
    pub(super) fn captcha_admission(&mut self) -> Option<Admission> {
        self.0.captcha_revision.take().map(Admission::Verified)
    }

    pub(super) async fn bind(
        self,
        conn: &mut AsyncPgConnection,
        account_id: &str,
    ) -> Result<(), db::TransactionError> {
        self.0
            .consume(conn)
            .await
            .map_err(|err| signup_email_error(err.0))?;
        let address = self
            .0
            .address
            .as_deref()
            .ok_or_else(proofs::invalid_proof)?;
        bind(conn, account_id, address)
            .await
            .map_err(|err| signup_email_error(err.0).into())
    }
}

fn signup_email_error(err: ServerFnError) -> ServerFnError {
    match err {
        ServerFnError::ServerError { code, message, .. } => ServerFnError::ServerError {
            code,
            message,
            details: Some(serde_json::json!({ SIGNUP_EMAIL_ERROR: true })),
        },
        other => other,
    }
}

async fn bind(
    conn: &mut AsyncPgConnection,
    account: &str,
    address: &str,
) -> Result<(), db::TransactionError> {
    let key = address.to_ascii_lowercase();
    let result = diesel::insert_into(emails::table)
        .values((
            emails::account_id.eq(account),
            emails::address.eq(address),
            emails::address_key.eq(&key),
        ))
        .on_conflict(emails::account_id)
        .do_update()
        .set((emails::address.eq(address), emails::address_key.eq(&key)))
        .execute(conn)
        .await;
    match result {
        Ok(_) => Ok(()),
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        )) => Err(error(409, "이 주소는 다른 계정에 연결돼 있습니다.").into()),
        Err(err) => Err(err.into()),
    }
}

fn recipient(input: &str) -> Result<&str, ServerFnError> {
    let input = input.trim();
    bare_address(input).ok_or_else(|| error(400, "올바른 이메일 주소를 입력해 주세요."))?;
    Ok(input)
}

fn mail_permit() -> Result<SemaphorePermit<'static>, ServerFnError> {
    if config().smtp.mailer().is_none() {
        return Err(error(403, "이 서버에서는 메일을 사용할 수 없습니다."));
    }
    SMTP_JOBS.try_acquire().map_err(|_| {
        error(
            429,
            "메일 발송이 잠시 제한됐습니다. 잠시 후 다시 시도해 주세요.",
        )
    })
}

async fn send(
    purpose: Purpose,
    recipient: &str,
    code: &str,
    _permit: SemaphorePermit<'_>,
) -> Result<(), ServerFnError> {
    let failed = || error(503, "메일을 보내지 못했습니다. 잠시 후 다시 시도해 주세요.");
    let mailer = config().smtp.mailer().ok_or_else(failed)?;
    let recipient = bare_address(recipient).ok_or_else(failed)?;
    let subject = match purpose {
        Purpose::Signup => "계정 만들기 이메일 확인",
        Purpose::Binding => "계정에 연결할 이메일 확인",
        Purpose::Reset => "비밀번호 재설정 이메일 확인",
    };
    let origin = config().public_url.trim_end_matches('/');
    let minutes = proofs::PROOF_MINUTES;
    let body = format!("{origin}\r\n\r\n{subject} 코드입니다. 요청한 화면에서 입력해 주세요.\r\n\r\n{code}\r\n\r\n코드는 {minutes}분 동안 사용할 수 있습니다. 요청하지 않았다면 이 메일을 무시해 주세요.\r\n");
    let message = Message::builder()
        .from(mailer.from.clone())
        .to(Mailbox::new(None, recipient))
        .subject(subject)
        .body(body)
        .map_err(|_| failed())?;
    tokio::time::timeout(mailer.timeout, mailer.transport.send(message))
        .await
        .map_err(|_| failed())?
        .map_err(|_| failed())?;
    Ok(())
}

async fn check_authenticator(
    conn: &mut AsyncPgConnection,
    account: &str,
    code: Option<&str>,
    now: u64,
) -> Result<(), db::TransactionError> {
    use super::authenticator;
    if let Some(step) = authenticator::required_step(conn, account, code, now).await? {
        authenticator::consume_step(conn, account, step).await?;
    }
    Ok(())
}
