mod verify;
mod widget;
pub(super) use widget::{isolate_widget_host, validate_origin};

use super::{auth, config, db, extensions::extension_packages as packages, signup_quiz};
use crate::{
    contracts::auth::{
        AdminCaptcha, CaptchaProof, CaptchaSelection, ProviderPackage, SignupCaptcha,
        SIGNUP_CAPTCHA_ERROR,
    },
    extensions::{CaptchaProvider, Manifest, SIGNUP_CAPTCHA},
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::Value;
use uuid::Uuid;

pub(super) fn captcha_error(code: u16, message: &str) -> ServerFnError {
    ServerFnError::ServerError {
        code,
        message: message.to_owned(),
        details: Some(serde_json::json!({ (SIGNUP_CAPTCHA_ERROR): true })),
    }
}

fn unavailable() -> ServerFnError {
    captcha_error(
        503,
        "가입 확인을 이용할 수 없습니다. 잠시 후 다시 시도해 주세요.",
    )
}

pub(super) fn changed() -> ServerFnError {
    captcha_error(
        409,
        "가입 확인 설정이 변경되었습니다. 새 확인을 완료해 주세요.",
    )
}

pub(super) fn required() -> ServerFnError {
    captcha_error(403, "가입 확인을 완료한 뒤 다시 시도해 주세요.")
}

diesel::table! {
    signup_captcha_settings (singleton) {
        singleton -> Bool,
        revision -> Text,
        package_id -> Nullable<Text>,
        package_digest -> Nullable<Text>,
        site_key -> Nullable<Text>,
    }
}

use signup_captcha_settings as settings;

#[derive(Queryable, Selectable)]
#[diesel(table_name = signup_captcha_settings)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct StoredSettings {
    revision: String,
    package_id: Option<String>,
    package_digest: Option<String>,
    site_key: Option<String>,
}

impl StoredSettings {
    fn selection(&self) -> Result<Option<CaptchaSelection>, ServerFnError> {
        match (&self.package_id, &self.package_digest, &self.site_key) {
            (None, None, None) => Ok(None),
            (Some(id), Some(digest), Some(key)) => Ok(Some(CaptchaSelection {
                package_id: id.clone(),
                package_digest: digest.clone(),
                site_key: key.clone(),
            })),
            _ => Err(unavailable()),
        }
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = packages)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct StoredPackage {
    id: String,
    digest: String,
    manifest: Value,
    enabled: bool,
    generation: i64,
}

impl StoredPackage {
    fn provider(&self) -> Result<CaptchaProvider, ServerFnError> {
        Manifest::deserialize(&self.manifest)
            .ok()
            .filter(|manifest| manifest.grants(SIGNUP_CAPTCHA))
            .and_then(|manifest| manifest.signup_captcha)
            .ok_or_else(unavailable)
    }

    fn usable(
        &self,
        selection: &CaptchaSelection,
    ) -> Result<Option<CaptchaProvider>, ServerFnError> {
        let provider = self.provider()?;
        let usable = match provider {
            CaptchaProvider::LocalQuiz => {
                self.id == super::signup_quiz::PACKAGE_ID
                    && self.enabled
                    && self.digest == selection.package_digest
                    && valid_site_key(provider, &selection.site_key)
            }
            _ => {
                self.enabled
                    && self.digest == selection.package_digest
                    && valid_site_key(provider, &selection.site_key)
                    && config().captcha_widget_origin.is_some()
                    && secret(provider).is_some()
            }
        };
        Ok(usable.then_some(provider))
    }
}

use serde::Deserialize;

fn secret(provider: CaptchaProvider) -> Option<&'static str> {
    let value = match provider {
        CaptchaProvider::Recaptcha => config().recaptcha_secret.as_deref(),
        CaptchaProvider::Hcaptcha => config().hcaptcha_secret.as_deref(),
        CaptchaProvider::LocalQuiz => return None,
    }?;
    (!value.is_empty() && value.len() <= 512 && value.bytes().all(|byte| byte.is_ascii_graphic()))
        .then_some(value)
}

fn valid_site_key(provider: CaptchaProvider, key: &str) -> bool {
    match provider {
        CaptchaProvider::Recaptcha => {
            (20..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                && key != "6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI"
        }
        CaptchaProvider::Hcaptcha => {
            key.len() == 36
                && Uuid::parse_str(key).is_ok()
                && !matches!(
                    key.to_ascii_lowercase().as_str(),
                    "10000000-ffff-ffff-ffff-000000000001"
                        | "20000000-ffff-ffff-ffff-000000000002"
                        | "30000000-ffff-ffff-ffff-000000000003"
                )
        }
        CaptchaProvider::LocalQuiz => key.is_empty(),
    }
}

async fn stored_settings(
    conn: &mut AsyncPgConnection,
    lock: bool,
) -> Result<StoredSettings, ServerFnError> {
    let query = settings::table
        .find(true)
        .select(StoredSettings::as_select());
    if lock {
        query.for_share().first(conn).await
    } else {
        query.first(conn).await
    }
    .map_err(db::internal)
}

async fn stored_package(
    conn: &mut AsyncPgConnection,
    id: &str,
    lock: bool,
) -> Result<Option<StoredPackage>, ServerFnError> {
    let query = packages::table
        .find(id)
        .filter(packages::approved.contains([SIGNUP_CAPTCHA].as_slice()))
        .select(StoredPackage::as_select());
    let result = if lock {
        query.for_share().first(conn).await
    } else {
        query.first(conn).await
    };
    result.optional().map_err(db::internal)
}

struct Active {
    provider: CaptchaProvider,
    revision: String,
    site_key: String,
}

enum Policy {
    Off(String),
    Unavailable,
    Required(Active),
}

async fn policy(conn: &mut AsyncPgConnection, lock: bool) -> Result<Policy, ServerFnError> {
    let settings = stored_settings(conn, lock).await?;
    let Some(selection) = settings.selection()? else {
        return Ok(Policy::Off(settings.revision));
    };
    let Some(package) = stored_package(conn, &selection.package_id, lock).await? else {
        return Ok(Policy::Unavailable);
    };
    let Some(provider) = package.usable(&selection)? else {
        return Ok(Policy::Unavailable);
    };
    let base_revision = format!("{}-{}", settings.revision, package.generation);
    let revision = if provider == CaptchaProvider::LocalQuiz {
        let base_revision = format!("{base_revision}-{}", package.digest);
        let Some(admin_revision) = signup_quiz::configuration_revision(conn)
            .await
            .map_err(|error| error.0)?
        else {
            return Ok(Policy::Unavailable);
        };
        format!("{base_revision}-{admin_revision}")
    } else {
        base_revision
    };
    Ok(Policy::Required(Active {
        provider,
        revision,
        site_key: selection.site_key,
    }))
}

pub(crate) async fn public_config() -> Result<SignupCaptcha, ServerFnError> {
    let mut conn = db::connection().await?;
    match policy(&mut conn, false).await? {
        Policy::Off(_) => Ok(SignupCaptcha::Off),
        Policy::Unavailable => Ok(SignupCaptcha::Unavailable),
        Policy::Required(active) if active.provider == CaptchaProvider::LocalQuiz => {
            drop(conn);
            let challenge = signup_quiz::resume_or_issue(&active.revision).await?;
            Ok(SignupCaptcha::LocalQuiz {
                revision: challenge.revision,
                challenge_id: challenge.id,
                questions: challenge.questions,
                remaining_refreshes: challenge.remaining_refreshes,
                consumed: challenge.consumed,
            })
        }
        Policy::Required(active) => Ok(SignupCaptcha::Required {
            provider: active.provider,
            revision: active.revision,
            origin: config()
                .captcha_widget_origin
                .as_ref()
                .ok_or_else(unavailable)?
                .origin()
                .ascii_serialization(),
        }),
    }
}

async fn local_quiz_policy(
    conn: &mut AsyncPgConnection,
    lock: bool,
) -> Result<Active, ServerFnError> {
    match policy(conn, lock).await? {
        Policy::Required(active) if active.provider == CaptchaProvider::LocalQuiz => Ok(active),
        Policy::Unavailable => Err(unavailable()),
        _ => Err(changed()),
    }
}

pub(crate) async fn redraw_quiz(challenge_id: String) -> Result<SignupCaptcha, ServerFnError> {
    let active = {
        let mut conn = db::connection().await?;
        local_quiz_policy(&mut conn, false).await?
    };
    let challenge = signup_quiz::redraw(&challenge_id, &active.revision).await?;
    Ok(SignupCaptcha::LocalQuiz {
        revision: challenge.revision,
        challenge_id: challenge.id,
        questions: challenge.questions,
        remaining_refreshes: challenge.remaining_refreshes,
        consumed: challenge.consumed,
    })
}

pub(crate) async fn verify_quiz(
    revision: &str,
    challenge_id: &str,
    answers: &[String],
) -> Result<CaptchaProof, ServerFnError> {
    let session = signup_quiz::verification_session(challenge_id)?;
    let mut conn = db::connection().await?;
    let proof = conn
        .transaction::<_, db::TransactionError, _>(async |conn| {
            let active = local_quiz_policy(conn, true).await?;
            if active.revision != revision {
                return Err(changed().into());
            }
            signup_quiz::verify_on(conn, revision, challenge_id, answers, &session).await
        })
        .await
        .map_err(|error| error.0)?;
    proof.ok_or_else(|| {
        captcha_error(
            403,
            "답이 맞지 않습니다. 새 문제를 받아 다시 시도해 주세요.",
        )
    })
}

pub(crate) async fn admin_config() -> Result<AdminCaptcha, ServerFnError> {
    let mut conn = db::connection().await?;
    let settings = stored_settings(&mut conn, false).await?;
    let selection = settings.selection()?;
    let mut ready = false;
    let rows = packages::table
        .filter(packages::approved.contains([SIGNUP_CAPTCHA].as_slice()))
        .order(packages::id)
        .select(StoredPackage::as_select())
        .load::<StoredPackage>(&mut conn)
        .await
        .map_err(db::internal)?;
    let mut package_list = Vec::with_capacity(rows.len());
    for row in rows {
        let provider = row.provider()?;
        if let Some(selection) = selection
            .as_ref()
            .filter(|selection| selection.package_id == row.id)
        {
            ready = row.usable(selection)?.is_some();
            if ready && provider == CaptchaProvider::LocalQuiz {
                ready = super::signup_quiz::configured(&mut conn)
                    .await
                    .map_err(|error| error.0)?;
            }
        }
        package_list.push(ProviderPackage {
            id: row.id,
            digest: row.digest,
            enabled: row.enabled,
            provider,
            secret_ready: provider == CaptchaProvider::LocalQuiz || secret(provider).is_some(),
        });
    }
    let widget_origin = config()
        .captcha_widget_origin
        .as_ref()
        .map(|origin| origin.origin().ascii_serialization());
    Ok(AdminCaptcha {
        revision: settings.revision,
        selection,
        packages: package_list,
        widget_origin,
        ready,
    })
}

pub(crate) async fn update_config(
    expected: &str,
    selection: Option<&CaptchaSelection>,
) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let current = settings::table
            .find(true)
            .select(StoredSettings::as_select())
            .for_update()
            .first::<StoredSettings>(conn)
            .await?;
        if current.revision != expected {
            return Err(changed().into());
        }
        let (id, digest, key) = if let Some(selection) = selection {
            let package = stored_package(conn, &selection.package_id, true)
                .await?
                .ok_or_else(|| auth::error(400, "승인된 CAPTCHA 플러그인을 설치해 주세요."))?;
            let provider = package.provider()?;
            if !valid_site_key(provider, &selection.site_key) {
                return Err(auth::error(
                    400,
                    "테스트 키가 아닌 올바른 공개 사이트 키를 입력해 주세요.",
                )
                .into());
            }
            if package.usable(selection)?.is_none() {
                return Err(auth::error(
                    409,
                    "플러그인 활성화, 위젯 주소, 서버 비밀 키와 플러그인 버전을 확인해 주세요.",
                )
                .into());
            }
            if provider == CaptchaProvider::LocalQuiz
                && !super::signup_quiz::configured(conn)
                    .await
                    .map_err(|error| error.0)?
            {
                return Err(
                    auth::error(409, "가입 퀴즈를 먼저 관리 화면에서 설정해 주세요.").into(),
                );
            }
            (
                Some(selection.package_id.as_str()),
                Some(selection.package_digest.as_str()),
                Some(selection.site_key.as_str()),
            )
        } else {
            (None, None, None)
        };
        if id == current.package_id.as_deref()
            && digest == current.package_digest.as_deref()
            && key == current.site_key.as_deref()
        {
            return Ok(());
        }
        diesel::update(settings::table.find(true))
            .set((
                settings::revision.eq(Uuid::new_v4().to_string()),
                settings::package_id.eq(id),
                settings::package_digest.eq(digest),
                settings::site_key.eq(key),
            ))
            .execute(conn)
            .await?;
        Ok(())
    })
    .await
    .map_err(|error| error.0)
}

pub(super) enum Admission {
    Bootstrap,
    Open(String),
    Verified(String),
    LocalQuiz(String, signup_quiz::Continuation),
}

impl Admission {
    pub(super) async fn prepare(proof: Option<CaptchaProof>) -> Result<Self, ServerFnError> {
        let mut conn = db::connection().await?;
        match policy(&mut conn, false).await? {
            Policy::Off(revision) if proof.is_none() => Ok(Self::Open(revision)),
            Policy::Off(_) => Err(changed()),
            Policy::Unavailable => Err(unavailable()),
            Policy::Required(active) => {
                let proof = proof.ok_or_else(required)?;
                if active.revision != proof.revision {
                    return Err(changed());
                }
                if active.provider == CaptchaProvider::LocalQuiz {
                    let continuation = signup_quiz::Continuation::prepare(&mut conn, proof).await?;
                    return Ok(Self::LocalQuiz(active.revision, continuation));
                }
                drop(conn);
                let secret = secret(active.provider).ok_or_else(unavailable)?;
                let hostname = config()
                    .captcha_widget_origin
                    .as_ref()
                    .and_then(url::Url::host_str)
                    .ok_or_else(unavailable)?;
                let token = proof.token.as_deref().ok_or_else(required)?;
                verify::verify(active.provider, secret, &active.site_key, hostname, token).await?;
                Ok(Self::Verified(active.revision))
            }
        }
    }

    pub(super) async fn confirm(self, conn: &mut AsyncPgConnection) -> Result<(), ServerFnError> {
        match (self, policy(conn, true).await?) {
            (Self::Open(before), Policy::Off(after)) if before == after => Ok(()),
            (Self::LocalQuiz(before, continuation), Policy::Required(after))
                if after.provider == CaptchaProvider::LocalQuiz && before == after.revision =>
            {
                continuation.confirm(conn, &after.revision).await
            }
            (Self::Verified(before), Policy::Required(after))
                if after.provider != CaptchaProvider::LocalQuiz && before == after.revision =>
            {
                Ok(())
            }
            (_, Policy::Unavailable) => Err(unavailable()),
            _ => Err(changed()),
        }
    }
}

#[cfg(test)]
impl Admission {
    pub(super) async fn open_fixture(conn: &mut AsyncPgConnection) -> Self {
        match policy(conn, false).await.unwrap() {
            Policy::Off(revision) => Self::Open(revision),
            _ => panic!("isolated fixture must start with CAPTCHA off"),
        }
    }
}
