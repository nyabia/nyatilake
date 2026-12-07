use super::super::{db, schema::federation_instance_key};
use anyhow::Result;
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use rsa::{Generate, PrivateKey};
use serde_json::json;
use tokio::sync::OnceCell;
use url::Url;

pub(super) const USERNAME: &str = "nyatilake.instance";
pub(in crate::server) const ACTOR_PATH: &str = "/ap/instance";
pub(in crate::server) const OUTBOX_PATH: &str = "/ap/instance/outbox";

pub(super) struct KeyPair {
    pub(super) public_key: String,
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
    format!("{}{ACTOR_PATH}", super::origin())
}

pub(super) struct InstanceActor {
    pub(super) key_id: String,
    pub(super) keys: KeyPair,
}

impl InstanceActor {
    pub(super) async fn get() -> Result<&'static Self> {
        static ACTOR: OnceCell<InstanceActor> = OnceCell::const_new();
        ACTOR
            .get_or_try_init(|| async {
                let mut conn = db::connection()
                    .await
                    .map_err(|_| super::inbox::Retryable)?;
                let lookup = || {
                    federation_instance_key::table
                        .filter(federation_instance_key::singleton.eq(true))
                        .select((
                            federation_instance_key::public_key,
                            federation_instance_key::private_key,
                        ))
                };
                let keys = match lookup()
                    .first::<(String, String)>(&mut conn)
                    .await
                    .optional()?
                {
                    Some((public_key, private_key)) => KeyPair {
                        public_key,
                        private_key,
                    },
                    None => {
                        let keys = KeyPair::generate().await?;
                        diesel::insert_into(federation_instance_key::table)
                            .values((
                                federation_instance_key::public_key.eq(&keys.public_key),
                                federation_instance_key::private_key.eq(&keys.private_key),
                            ))
                            .on_conflict_do_nothing()
                            .execute(&mut conn)
                            .await?;
                        let (public_key, private_key) =
                            lookup().first::<(String, String)>(&mut conn).await?;
                        KeyPair {
                            public_key,
                            private_key,
                        }
                    }
                };
                Ok(Self {
                    key_id: format!("{}#main-key", uri()),
                    keys,
                })
            })
            .await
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
    actor_response(
        &super::origin(),
        &identity.key_id,
        &identity.keys.public_key,
    )
}

fn actor_response(origin: &str, key_id: &str, public_key: &str) -> Response {
    let id = format!("{origin}{ACTOR_PATH}");
    super::public::response(json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": id, "type": "Application", "preferredUsername": USERNAME,
        "inbox": format!("{origin}/ap/inbox"),
        "outbox": format!("{origin}{OUTBOX_PATH}"),
        "publicKey": {"id": key_id, "owner": id, "publicKeyPem": public_key}
    }))
}

pub async fn outbox() -> Response {
    outbox_response(&super::origin())
}

fn outbox_response(origin: &str) -> Response {
    // The instance actor signs server-to-server reads; it publishes no activities.
    super::public::response(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{origin}{OUTBOX_PATH}"),
        "type": "OrderedCollection",
        "totalItems": 0,
        "orderedItems": []
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{body::to_bytes, http::header};
    use serde_json::Value;

    async fn document(response: Response) -> Value {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/activity+json"
        );
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn instance_actor_advertises_a_same_origin_empty_outbox() {
        let origin = "https://local.example";
        let key_id = "https://local.example/ap/instance#main-key";
        let actor = document(actor_response(origin, key_id, "test public key")).await;
        let id = Url::parse(actor["id"].as_str().unwrap()).unwrap();
        let outbox_id = Url::parse(actor["outbox"].as_str().unwrap()).unwrap();
        assert_eq!(outbox_id.origin(), id.origin());
        assert_eq!(outbox_id.path(), "/ap/instance/outbox");

        let outbox = document(outbox_response(origin)).await;
        assert_eq!(outbox["id"], actor["outbox"]);
        assert_eq!(outbox["type"], "OrderedCollection");
        assert_eq!(outbox["totalItems"], 0);
        assert_eq!(outbox["orderedItems"], json!([]));
    }
}
