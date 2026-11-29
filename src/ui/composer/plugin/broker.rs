use super::{attachment_limit_error, AttachmentActions, Invocation, UNAVAILABLE};
use crate::ui::{
    composer::attachments::{PendingFile, MAX_ATTACHMENTS},
    shared::bytes_label,
    AppState,
};
use dioxus::prelude::*;
use futures_util::future::{select, Either};
use gloo_timers::future::TimeoutFuture;
use std::rc::Rc;
use web_sys::{
    js_sys::{Date, Object, Reflect},
    wasm_bindgen::{closure::Closure, JsCast, JsValue},
    File, HtmlIFrameElement, MessageEvent, Window,
};

const CHANNEL: &str = "nyatilake-attachment-editor";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Connecting,
    Loading,
    Drawing,
    Checking,
    Closing,
}

struct Listener {
    window: Window,
    callback: Closure<dyn FnMut(MessageEvent)>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("message", self.callback.as_ref().unchecked_ref());
    }
}

struct Broker {
    window: Window,
    origin: String,
    session: String,
}

impl Broker {
    fn connect(
        frame_id: &str,
        session: String,
        receive: Callback<(Rc<Self>, JsValue)>,
    ) -> Option<(HtmlIFrameElement, Listener)> {
        let window = web_sys::window()?;
        let frame: HtmlIFrameElement = window
            .document()?
            .get_element_by_id(frame_id)?
            .dyn_into()
            .ok()?;
        let broker = Rc::new(Broker {
            window: frame.content_window()?,
            origin: window.location().origin().ok()?,
            session,
        });
        let callback = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if event.origin() != broker.origin
                || !event
                    .source()
                    .is_some_and(|source| Object::is(source.as_ref(), broker.window.as_ref()))
            {
                return;
            }
            let data = event.data();
            if field(&data, "version").as_f64() == Some(1.0)
                && field(&data, "channel").as_string().as_deref() == Some(CHANNEL)
                && field(&data, "session").as_string().as_deref() == Some(broker.session.as_str())
            {
                receive.call((broker.clone(), data));
            }
        });
        window
            .add_event_listener_with_callback("message", callback.as_ref().unchecked_ref())
            .ok()?;
        Some((frame, Listener { window, callback }))
    }

    fn send(&self, kind: &str, request: Option<&str>, message: Option<&str>) -> bool {
        let packet = Object::new();
        for (key, value) in [
            ("channel", CHANNEL.into()),
            ("version", 1.into()),
            ("session", self.session.as_str().into()),
            ("type", kind.into()),
        ] {
            let _ = Reflect::set(&packet, &key.into(), &value);
        }
        if let Some(request) = request {
            let _ = Reflect::set(&packet, &"requestId".into(), &request.into());
        }
        if let Some(message) = message {
            let _ = Reflect::set(&packet, &"message".into(), &message.into());
        }
        self.window.post_message(&packet, &self.origin).is_ok()
    }
}

fn field(data: &JsValue, key: &str) -> JsValue {
    Reflect::get(data, &key.into()).unwrap_or(JsValue::UNDEFINED)
}

#[component]
pub(super) fn Frame(actions: AttachmentActions, invocation: Invocation) -> Element {
    let state = use_context::<AppState>();
    let mut error = actions.error;
    let mut phase = use_signal(|| Phase::Connecting);
    let mut listener = use_signal(|| None::<Listener>);
    let session = invocation.session.simple().to_string();
    let frame_id = format!("attachment-editor-{session}");
    let endpoint = format!(
        "/extensions/attachment-editor/{}/{session}",
        invocation.action.id
    );
    let receive = use_callback(move |(broker, data): (Rc<Broker>, JsValue)| {
        if !actions.is_current(state, &invocation) {
            return;
        }
        let current = *phase.peek();
        match (field(&data, "type").as_string().as_deref(), current) {
            (Some("broker-ready"), Phase::Connecting) => {
                if field(&data, "url").as_string().as_deref()
                    != Some(invocation.action.url.as_str())
                    || field(&data, "protocol").as_string().as_deref()
                        != Some(invocation.action.protocol.as_str())
                    || !broker.send("start", None, None)
                {
                    error.set(Some(UNAVAILABLE.into()));
                    actions.cancel.call(());
                    return;
                }
                phase.set(Phase::Loading);
            }
            (Some("opened"), Phase::Loading) => phase.set(Phase::Drawing),
            (Some("unavailable"), Phase::Loading | Phase::Connecting) => {
                error.set(Some("외부 그림 편집기를 시작하지 못했어요. 최신 WebGPU 지원 브라우저에서 다시 시도해 주세요.".into()));
                actions.cancel.call(());
            }
            (Some("closed"), Phase::Drawing | Phase::Closing) => actions.cancel.call(()),
            (Some("complete"), Phase::Drawing) => {
                let Some(request) = field(&data, "requestId").as_string().filter(|id| {
                    (1..=128).contains(&id.len())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                }) else {
                    return;
                };
                let Ok(file) = field(&data, "file").dyn_into::<File>() else {
                    return;
                };
                let Some(deadline) = field(&data, "deadline").as_f64() else {
                    return;
                };
                let invocation = invocation.clone();
                phase.set(Phase::Checking);
                spawn(async move {
                    let active = crate::api::attachment_actions();
                    futures_util::pin_mut!(active);
                    let result = select(active, TimeoutFuture::new(8000)).await;
                    if !actions.is_current(state, &invocation) {
                        return;
                    }
                    match result {
                        Either::Left((Ok(entries), _)) if entries.contains(&invocation.action) => {}
                        Either::Left(_) => {
                            error.set(Some(UNAVAILABLE.into()));
                            actions.cancel.call(());
                            return;
                        }
                        Either::Right(_) => {
                            phase.set(Phase::Drawing);
                            broker.send(
                                "rejected",
                                Some(&request),
                                Some("그림 편집 확장을 확인하지 못했어요."),
                            );
                            return;
                        }
                    }
                    if Date::now() >= deadline {
                        phase.set(Phase::Drawing);
                        return;
                    }
                    let mut draft = actions.draft;
                    let files = draft.files.peek().len();
                    match pending_file(files, *state.max_upload_bytes.peek(), file) {
                        Ok(file) => {
                            draft.files.write().push(file);
                            actions.invalidate.call(());
                            phase.set(Phase::Closing);
                            if !broker.send("accepted", Some(&request), None) {
                                actions.cancel.call(());
                            }
                        }
                        Err(message) => {
                            phase.set(Phase::Drawing);
                            broker.send("rejected", Some(&request), Some(&message));
                        }
                    }
                });
            }
            _ => {}
        }
    });
    use_drop(move || listener.set(None));
    let status = match phase() {
        Phase::Connecting | Phase::Loading => "외부 그림 편집기를 여는 중…",
        Phase::Checking => "그림 첨부를 확인하는 중…",
        Phase::Closing => "그림을 첨부했어요.",
        Phase::Drawing => "",
    };

    rsx! {
        iframe {
            class: "attachment-editor-broker",
            id: "{frame_id}",
            title: "외부 그림 편집기",
            referrerpolicy: "no-referrer",
            onmounted: move |_| {
                let Some((frame, connection)) = Broker::connect(&frame_id, session.clone(), receive) else {
                    error.set(Some(UNAVAILABLE.into()));
                    actions.cancel.call(());
                    return;
                };
                listener.set(Some(connection));
                frame.set_src(&endpoint);
                spawn(async move {
                    TimeoutFuture::new(15000).await;
                    if *phase.peek() == Phase::Connecting {
                        error.set(Some(UNAVAILABLE.into()));
                        actions.cancel.call(());
                    }
                });
            },
        }
        if !status.is_empty() { p { class: "attachment-editor-status", role: "status", "{status}" } }
    }
}

fn pending_file(files: usize, max_bytes: u64, file: File) -> Result<PendingFile, String> {
    if files >= MAX_ATTACHMENTS {
        return Err(attachment_limit_error());
    }
    if file.size() > max_bytes as f64 {
        return Err(format!(
            "파일당 {}까지 첨부할 수 있어요.",
            bytes_label(max_bytes as i64)
        ));
    }
    if file.type_() != "image/png" || file.size() < 33.0 {
        return Err("PNG 그림이 아니에요.".into());
    }
    PendingFile::browser_png(file).ok_or_else(|| "그림 파일을 추가하지 못했어요.".into())
}
