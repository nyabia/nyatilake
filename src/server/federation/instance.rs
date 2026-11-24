use super::super::db;
use anyhow::Result;
use diesel::{prelude::*, sql_types::Text};
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    http::{header, HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use rsa::{Generate, PrivateKey};
use serde_json::json;
use tokio::sync::OnceCell;
use url::Url;

pub(super) const USERNAME: &str = "nyatilake.instance";

#[derive(QueryableByName)]
pub(super) struct KeyPair {
    #[diesel(sql_type = Text)]
    pub(super) public_key: String,
    #[diesel(sql_type = Text)]
    pub(super) private_key: String,
}

impl KeyPair {
    pub(super) async fn generate() -> Result<Self> {
        tokio::task::spawn_blocking(|| {
            use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
            let key = PrivateKey::generate();
            Ok(Self {
                public_key: key.to_public_key().to_public_key_pem(LineEnding::LF)?,
                private_key: key.to_pkcs8_pem(LineEnding::LF)?.to_string(),
            })
        })
        .await?
    }
}

pub(super) fn uri() -> String {
    format!("{}/ap/instance", super::origin())
}

pub(super) struct InstanceActor {
    pub(super) key_id: String,
    pub(super) keys: KeyPair,
}

impl InstanceActor {
    pub(super) async fn get() -> Result<&'static Self> {
        static ACTOR: OnceCell<InstanceActor> = OnceCell::const_new();
        ACTOR.get_or_try_init(|| async {
            let mut conn = db::connection().await.map_err(|_| super::inbox::Retryable)?;
            let lookup = || diesel::sql_query("SELECT public_key, private_key FROM federation_instance_key WHERE singleton");
            let keys = match lookup().get_result(&mut conn).await.optional()? {
                Some(keys) => keys,
                None => {
                    let keys = KeyPair::generate().await?;
                    diesel::sql_query("INSERT INTO federation_instance_key(public_key,private_key) VALUES ($1,$2) ON CONFLICT DO NOTHING")
                        .bind::<Text,_>(keys.public_key).bind::<Text,_>(keys.private_key)
                        .execute(&mut conn).await?;
                    lookup().get_result(&mut conn).await?
                }
            };
            Ok(Self { key_id: format!("{}#main-key", uri()), keys })
        }).await
    }

    pub(super) fn sign_get(&self, destination: &Url) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        let uri: Uri = destination.as_str().parse()?;
        super::signature::sign(
            &Method::GET,
            &uri,
            &mut headers,
            &[],
            &self.key_id,
            &self.keys.private_key,
        )?;
        Ok(headers)
    }
}

pub async fn actor() -> Response {
    let Ok(identity) = InstanceActor::get().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let id = uri();
    let host = super::origin();
    (
        [(header::CONTENT_TYPE, "application/activity+json")],
        Json(json!({
            "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
            "id": id, "type": "Application", "preferredUsername": USERNAME,
            "inbox": format!("{host}/ap/inbox"),
            "publicKey": {"id": identity.key_id, "owner": id, "publicKeyPem": identity.keys.public_key}
        })),
    ).into_response()
}
