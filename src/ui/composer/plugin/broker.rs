use super::{
    attachment_limit_error, Approval, AttachmentActions, EditorCommand, EditorControls, Invocation,
    Workbench, UNAVAILABLE,
};
use crate::{
    models::compose::MAX_ATTACHMENTS,
    ui::{composer::attachments::PendingFile, shared::bytes_label, AppState},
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
    Authorizing,
    Loading,
    Drawing,
    Checking,
    Closing,
    Unavailable,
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

struct Commands {
    broker: Rc<Broker>,
    complete: bool,
    download: bool,
    png_download: bool,
    png_copy: bool,
    recovery: bool,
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
        if kind == "start" || kind == "start-with-upload-confirmation" {
            let _ = Reflect::set(&packet, &"hostToolbar".into(), &true.into());
            let _ = Reflect::set(&packet, &"acceptsWebP".into(), &true.into());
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

fn reject_completion(
    broker: &Broker,
    mut phase: Signal<Phase>,
    mut notice: Signal<Option<String>>,
    request: &str,
    message: String,
) {
    broker.send("rejected", Some(request), Some(&message));
    notice.set(Some(message));
    phase.set(Phase::Drawing);
}

#[component]
pub(super) fn Frame(actions: AttachmentActions, invocation: Invocation) -> Element {
    let state = use_context::<AppState>();
    let mut notice = use_signal(|| None::<String>);
    let mut phase = use_signal(|| Phase::Connecting);
    let mut listener = use_signal(|| None::<Listener>);
    let mut commands = use_signal(|| None::<Commands>);
    let title = invocation.action.label.clone();
    let destination = invocation.action.url.clone();

    let mut pending_start = use_signal(|| None::<(Rc<Broker>, &'static str)>);
    let approval = use_memo({
        let action = invocation.action.clone();
        let viewer = invocation.revision.viewer;
        move || {
            let extensions = (state.extension_revision)();
            actions
                .catalog
                .read()
                .as_ref()
                .map_or(Approval::Refreshing, |catalog| {
                    catalog.approval(viewer, extensions, &action)
                })
        }
    });
    use_effect({
        let invocation = invocation.clone();
        move || {
            if phase() != Phase::Authorizing
                || approval() != Approval::Approved
                || !actions.is_current(state, &invocation)
            {
                return;
            }
            if let Some((broker, start)) = pending_start.write().take() {
                phase.set(if broker.send(start, None, None) {
                    Phase::Loading
                } else {
                    Phase::Unavailable
                });
            }
        }
    });
    let session = invocation.session.simple().to_string();
    let frame_id = format!("attachment-editor-{session}");
    let endpoint = format!(
        "/extensions/attachment-editor/{}/{session}",
        invocation.action.id
    );
    let send = use_callback({
        let invocation = invocation.clone();
        move |command: EditorCommand| {
            if *phase.peek() != Phase::Drawing || !actions.owns_draft(state, &invocation) {
                return;
            }
            let commands = commands.peek();
            let Some(commands) = commands.as_ref() else {
                return;
            };
            let kind = match command {
                EditorCommand::Complete
                    if commands.complete && actions.is_current(state, &invocation) =>
                {
                    "request-complete"
                }
                EditorCommand::Download if commands.download => "request-project-download",
                EditorCommand::PngDownload if commands.png_download => "request-png-download",
                EditorCommand::PngCopy if commands.png_copy => "request-png-copy",
                _ => return,
            };
            if commands.broker.send(kind, None, None) {
                notice.set(None);
            } else {
                notice.set(Some(
                    "편집기에 요청을 보내지 못했어요. 다시 시도해 주세요.".into(),
                ));
            }
        }
    });
    let receive = use_callback(move |(broker, data): (Rc<Broker>, JsValue)| {
        if !actions.owns_draft(state, &invocation) {
            return;
        }
        let current = *phase.peek();
        match (field(&data, "type").as_string().as_deref(), current) {
            (Some("broker-ready"), Phase::Connecting) => {
                let owner = field(&data, "accountId").as_string();
                let start = if owner.is_some() {
                    "start-with-upload-confirmation"
                } else {
                    "start"
                };
                if field(&data, "url").as_string().as_deref()
                    != Some(invocation.action.url.as_str())
                    || field(&data, "protocol").as_string().as_deref()
                        != Some(invocation.action.protocol.as_str())
                    || owner
                        .as_ref()
                        .is_some_and(|id| id != &invocation.account_id)
                {
                    phase.set(Phase::Unavailable);
                    return;
                }
                pending_start.set(Some((broker, start)));
                phase.set(Phase::Authorizing);
            }
            (Some("opened"), Phase::Loading) => {
                commands.set(Some(Commands {
                    broker,
                    complete: field(&data, "hostComplete").as_bool() == Some(true),
                    download: field(&data, "projectDownload").as_bool() == Some(true),
                    png_download: field(&data, "pngDownload").as_bool() == Some(true),
                    png_copy: field(&data, "pngCopy").as_bool() == Some(true),
                    recovery: field(&data, "recovery").as_bool() == Some(true),
                }));
                phase.set(Phase::Drawing);
            }
            (Some("recovery-busy"), Phase::Loading) => {
                notice.set(Some(
                    "다른 창에서 이 그림을 편집 중이에요. 그 창을 닫고 다시 열어 주세요.".into(),
                ));
                phase.set(Phase::Unavailable);
            }
            (Some("unavailable"), Phase::Loading | Phase::Connecting) => {
                notice.set(Some("외부 그림 편집기를 시작하지 못했어요. 최신 WebGPU 지원 브라우저에서 다시 시도해 주세요.".into()));
                phase.set(Phase::Unavailable);
            }
            (Some("closed"), Phase::Closing) | (Some("canceled"), Phase::Drawing) => {
                actions.cancel.call(());
            }
            (Some("result-error"), Phase::Drawing) => {
                notice.set(field(&data, "message").as_string());
            }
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
                let Some(deadline) = field(&data, "deadline").as_f64().filter(|n| n.is_finite())
                else {
                    return;
                };
                if !actions.is_current(state, &invocation) {
                    reject_completion(&broker, phase, notice, &request, UNAVAILABLE.into());
                    return;
                }
                let invocation = invocation.clone();
                notice.set(None);
                phase.set(Phase::Checking);
                let recovery = commands
                    .peek()
                    .as_ref()
                    .is_some_and(|commands| commands.recovery);
                spawn(async move {
                    let prepare = prepare_attachment(actions, state, &invocation, file, recovery);
                    futures_util::pin_mut!(prepare);
                    let remaining = (deadline - Date::now()).max(0.0) as u32;
                    let result = select(prepare, TimeoutFuture::new(remaining)).await;
                    if !actions.owns_draft(state, &invocation) {
                        return;
                    }
                    let result = match result {
                        Either::Left((result, _)) if Date::now() < deadline => result,
                        _ => Err("그림 첨부 시간이 초과되었어요. 다시 시도해 주세요.".into()),
                    };
                    let mut draft = actions.draft;
                    match result {
                        Ok(file) => {
                            if !actions.is_current(state, &invocation)
                                || draft.files.peek().len() >= MAX_ATTACHMENTS
                            {
                                let message = if actions.is_current(state, &invocation) {
                                    attachment_limit_error()
                                } else {
                                    UNAVAILABLE.into()
                                };
                                reject_completion(&broker, phase, notice, &request, message);
                                return;
                            }
                            // Seal this invocation before acknowledging its single attachment.
                            phase.set(Phase::Closing);
                            draft.files.write().push(file);
                            actions.invalidate.call(());
                            if broker.send("accepted", Some(&request), None) {
                                TimeoutFuture::new(if recovery { 6000 } else { 2000 }).await;
                            }
                            if actions.owns_draft(state, &invocation) {
                                actions.cancel.call(());
                            }
                        }
                        Err(message) => {
                            reject_completion(&broker, phase, notice, &request, message)
                        }
                    }
                });
            }
            _ => {}
        }
    });

    use_drop(move || listener.set(None));
    let current = phase();
    let commands = commands.read();
    let complete = commands.as_ref().is_some_and(|commands| commands.complete);
    let download = commands.as_ref().is_some_and(|commands| commands.download);
    let png_download = commands
        .as_ref()
        .is_some_and(|commands| commands.png_download);
    let png_copy = commands.as_ref().is_some_and(|commands| commands.png_copy);
    let recovery = commands.as_ref().is_some_and(|commands| commands.recovery);

    let notice = notice.read();
    let approval = approval();
    let awaiting_approval = matches!(current, Phase::Drawing | Phase::Authorizing);
    let status = match current {
        _ if awaiting_approval && approval == Approval::Refreshing => "그림 편집 확장을 다시 확인하고 있어요.",
        _ if awaiting_approval && approval == Approval::Failed => "연결을 확인한 뒤 ‘다시 확인’을 눌러 주세요.",
        _ if awaiting_approval && approval == Approval::Revoked => "그림 편집 확장이 변경되었거나 꺼져 있어 첨부할 수 없어요.",
        Phase::Connecting | Phase::Authorizing | Phase::Loading => "외부 그림 편집기를 여는 중…",
        Phase::Checking if recovery => "그림을 업로드하고 첨부하는 중…",
        Phase::Checking => "그림 첨부를 확인하는 중…",
        Phase::Closing => "그림을 첨부했어요.",
        Phase::Unavailable => notice.as_deref().unwrap_or(UNAVAILABLE),
        Phase::Drawing => notice.as_deref().unwrap_or(match (recovery, complete) {
            (true, true) => "편집기의 저장 상태를 확인하세요. ‘완료’를 누르면 그림을 업로드해 첨부해요.",
            (true, false) => "편집기의 저장 상태를 확인하세요. 편집기 안의 ‘완료’를 누르면 그림을 업로드해 첨부해요.",
            (false, true) => "자동 복구를 사용할 수 없어요. 닫기 전에 필요한 작업 파일을 저장해 주세요.",
            (false, false) => "자동 복구를 사용할 수 없어요. 닫기 전 작업 파일을 저장하거나 편집기 안의 ‘완료’로 첨부해 주세요.",
        }),
    };
    let controls = EditorControls {
        complete,
        download,
        png_download,
        png_copy,
        recovery,
        send: Some(send),
        blocked: current != Phase::Drawing,
        can_attach: current == Phase::Drawing && approval == Approval::Approved,
        retry: awaiting_approval && matches!(approval, Approval::Failed | Approval::Revoked),
        attached: current == Phase::Closing,
    };

    rsx! {
        Workbench {
            actions,
            title,
            destination,
            status: status.to_owned(),
            controls,
            iframe {
                class: "attachment-editor-broker",
                allow: "clipboard-write",
                id: "{frame_id}",
                title: "외부 그림 편집기",
                referrerpolicy: "no-referrer",
                onmounted: move |_| {
                    let Some((frame, connection)) = Broker::connect(&frame_id, session.clone(), receive) else {
                        phase.set(Phase::Unavailable);
                        return;
                    };
                    listener.set(Some(connection));
                    frame.set_src(&endpoint);
                    spawn(async move {
                        TimeoutFuture::new(15000).await;
                        if *phase.peek() == Phase::Connecting {
                            phase.set(Phase::Unavailable);
                        }
                    });
                },
            }
        }
    }
}

async fn prepare_attachment(
    actions: AttachmentActions,
    state: AppState,
    invocation: &Invocation,
    file: File,
    recovery: bool,
) -> Result<PendingFile, String> {
    let mut pending = pending_file(
        actions.draft.files.peek().len(),
        *state.max_upload_bytes.peek(),
        file,
    )?;
    let active = crate::api::extensions::attachment_actions()
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?;
    if !actions.is_current(state, invocation) || !active.contains(&invocation.action) {
        return Err(UNAVAILABLE.into());
    }

    if recovery {
        let image = pending
            .local_file()
            .expect("browser image is a local file")
            .clone();
        let attachment =
            crate::media_api::upload_media(None, Some(invocation.account_id.clone()), image.into())
                .await
                .map_err(|_| {
                    "그림을 업로드하지 못했어요. 로그인 상태와 연결을 확인하고 다시 시도해 주세요."
                        .to_owned()
                })?;
        pending.set_uploaded(attachment);
    }
    let viewer = crate::api::auth::current_account()
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?;
    if !viewer.is_some_and(|account| account.id == invocation.account_id) {
        return Err("이 그림을 열었던 계정으로 다시 로그인해 주세요.".into());
    }
    Ok(pending)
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
    if !matches!(file.type_().as_str(), "image/png" | "image/webp") || file.size() == 0.0 {
        return Err("PNG 또는 WebP 그림이 아니에요.".into());
    }
    PendingFile::browser_image(file).ok_or_else(|| "그림 파일을 추가하지 못했어요.".into())
}
