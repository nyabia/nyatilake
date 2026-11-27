use super::attachments::MAX_ATTACHMENTS;
use crate::ui::shared::bytes_label;
use dioxus::prelude::*;
use lucide_dioxus::*;
use serde::Deserialize;

const NYATIDRAW_MANIFEST: &str = include_str!("../../../plugins/nyatidraw/manifest.json");
// The adapter and the vendored upstream SDK are both host assets: the SDK is
// served unminified exactly as reviewed, and its module namespace is passed to
// the adapter, so no third-party origin is executed inside the composer.
const NYATIDRAW_ADAPTER: Asset =
    asset!("/plugins/nyatidraw/adapter.js", AssetOptions::js().with_module(true));
const NYATIDRAW_SDK: Asset = asset!(
    "/plugins/nyatidraw/nyatidraw.js",
    AssetOptions::js().with_module(true).with_minify(false)
);

#[allow(dead_code)]
#[derive(Clone, PartialEq, Deserialize)]
pub(super) struct AttachmentPluginManifest {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) icon: String,
    pub(super) adapter: String,
    pub(super) license: String,
    pub(super) homepage: String,
    pub(super) editor: String,
    pub(super) config: serde_json::Value,
    pub(super) sdk: PluginSdk,
}

#[allow(dead_code)]
#[derive(Clone, PartialEq, Deserialize)]
pub(super) struct PluginSdk {
    pub(super) file: String,
    pub(super) version: String,
    pub(super) license: String,
    pub(super) sha256: String,
}

#[derive(Clone)]
pub(super) struct AttachmentPlugin {
    pub(super) manifest: AttachmentPluginManifest,
    pub(super) adapter: Asset,
    pub(super) sdk: Asset,
}

pub(super) fn attachment_plugins() -> Vec<AttachmentPlugin> {
    [NYATIDRAW_MANIFEST]
        .into_iter()
        .filter_map(|json| serde_json::from_str::<AttachmentPluginManifest>(json).ok())
        .map(|manifest| AttachmentPlugin {
            manifest,
            adapter: NYATIDRAW_ADAPTER,
            sdk: NYATIDRAW_SDK,
        })
        .collect()
}

#[component]
fn PluginIcon(name: String) -> Element {
    match name.as_str() {
        "pencil" => rsx! { Pencil {} },
        "brush" => rsx! { Brush {} },
        "palette" => rsx! { Palette {} },
        "image-plus" => rsx! { ImagePlus {} },
        _ => rsx! { Pencil {} },
    }
}

#[component]
pub(super) fn AttachmentPluginButton(
    manifest: AttachmentPluginManifest,
    disabled: bool,
    open: bool,
    on_click: EventHandler<()>,
) -> Element {
    let label = if open {
        format!("{} 취소", manifest.name)
    } else {
        format!("{} · {}", manifest.name, manifest.description)
    };
    rsx! {
        button {
            class: if open { "icon-button attachment-plugin-button active" } else { "icon-button attachment-plugin-button" },
            r#type: "button",
            title: "{label}",
            aria_label: "{label}",
            aria_pressed: open,
            disabled,
            onclick: move |_| on_click.call(()),
            if open {
                LoaderCircle { class: "loading-icon" }
            } else {
                PluginIcon { name: manifest.icon.clone() }
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum PluginMessage {
    Opened,
    Complete {
        base64: String,
        width: u32,
        height: u32,
    },
    Cancelled,
    Error {
        message: String,
        #[serde(default)]
        fatal: bool,
    },
    Closed {
        reason: String,
    },
}

pub(super) fn decode_png(
    base64: &str,
    max_bytes: u64,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.as_bytes())
        .map_err(|_| "그림 데이터를 읽지 못했어요.".to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "파일당 {}까지 첨부할 수 있어요.",
            bytes_label(max_bytes as i64)
        ));
    }
    if bytes.len() < 33
        || !bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
        || &bytes[12..16] != b"IHDR"
    {
        return Err("PNG 그림이 아니에요.".into());
    }
    let actual_width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let actual_height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if actual_width != width || actual_height != height {
        return Err("PNG 크기 정보가 맞지 않아요.".into());
    }
    Ok(bytes)
}

pub(super) fn open_script(plugin: &AttachmentPlugin) -> String {
    let adapter = serde_json::to_string(&plugin.adapter.to_string())
        .unwrap_or_else(|_| "\"\"".into());
    let sdk = serde_json::to_string(&plugin.sdk.to_string()).unwrap_or_else(|_| "\"\"".into());
    let editor = serde_json::to_string(&plugin.manifest.editor).unwrap_or_else(|_| "\"\"".into());
    let config = serde_json::to_string(&plugin.manifest.config).unwrap_or_else(|_| "{}".into());
    r#"
const adapter = await import(__ADAPTER__);
const sdk = await import(__SDK__);
let session = null;
let pendingComplete = null;
let closedResolve = null;
const closed = new Promise(resolve => { closedResolve = resolve; });
const send = (message) => dioxus.send(message);
try {
    session = adapter.openNyati(sdk, {
        editorUrl: __EDITOR__,
        config: __CONFIG__,
        onComplete: async (result) => {
            const decision = new Promise((resolve, reject) => { pendingComplete = { resolve, reject }; });
            send({ type: "complete", base64: result.base64, width: result.width, height: result.height });
            const reply = await decision;
            if (reply.type !== "accepted") {
                throw new Error(reply.message || "첨부를 추가하지 못했어요.");
            }
        },
        onCancel: () => send({ type: "cancelled" }),
        onError: (error) => send({
            type: "error",
            fatal: false,
            message: error instanceof Error ? error.message : String(error),
        }),
        onClose: ({ reason }) => {
            send({ type: "closed", reason });
            closedResolve();
        },
    });
    await session.ready;
    send({ type: "opened" });
    while (true) {
        const command = await Promise.race([dioxus.recv(), closed]);
        if (command === undefined || command.type === "closed") break;
        if (command.type === "cancel") {
            session.dispose();
            break;
        }
        if ((command.type === "accepted" || command.type === "rejected") && pendingComplete) {
            const pending = pendingComplete;
            pendingComplete = null;
            pending.resolve(command);
        }
    }
} catch (error) {
    send({
        type: "error",
        fatal: true,
        message: error instanceof Error ? error.message : String(error),
    });
    try { session?.dispose(); } catch (_) {}
}
"#
    .replace("__ADAPTER__", &adapter)
    .replace("__SDK__", &sdk)
    .replace("__EDITOR__", &editor)
    .replace("__CONFIG__", &config)
}

pub(super) fn attachment_limit_error() -> String {
    format!("파일은 한 글에 {MAX_ATTACHMENTS}개까지 첨부할 수 있어요.")
}
