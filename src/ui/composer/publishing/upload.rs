use super::{AppState, Phase, Upload, UploadError};
use crate::models::note::Attachment;
use uuid::Uuid;
use web_sys::{
    js_sys::{futures::JsFuture, Promise},
    wasm_bindgen::{closure::Closure, JsCast},
    ProgressEvent, XmlHttpRequest, XmlHttpRequestUpload,
};

// The native FileStream client sends the Blob, but doesn't expose send progress.
// Keep its HTTP contract; never read/copy the file or infer progress from a clock.
pub(super) async fn send(
    upload: &Upload,
    account: &str,
    state: AppState,
    key: Uuid,
) -> Result<Attachment, UploadError> {
    let file = upload
        .file
        .inner()
        .downcast_ref::<web_sys::File>()
        .ok_or(UploadError {
            status: 415,
            rejection: None,
        })?;
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("expected_account_id", account);
    if upload.high_quality.is_some() {
        query.append_pair("high_quality", "true");
    }

    let xhr = XmlHttpRequest::new().map_err(|_| UploadError::NETWORK)?;
    xhr.open("POST", &format!("/api/media/upload?{}", query.finish()))
        .map_err(|_| UploadError::NETWORK)?;
    let mime = file.type_();
    let disposition = "attachment; filename=\"attachment\"";
    let size = file.size().to_string();
    for (name, value) in [
        ("Accept", "application/json"),
        ("Content-Type", mime.as_str()),
        ("X-Content-Size", &size),
        ("Content-Disposition", disposition),
    ] {
        xhr.set_request_header(name, value)
            .map_err(|_| UploadError::NETWORK)?;
    }

    let ordinal = upload.index + 1;
    let total = upload.total;
    let progress = Closure::<dyn FnMut(ProgressEvent)>::new(move |event: ProgressEvent| {
        if event.length_computable() && event.total() > 0.0 {
            let percent = (100.0 * event.loaded() / event.total())
                .floor()
                .clamp(0.0, 100.0) as u8;
            state.upload_event(
                key,
                Phase::Uploading {
                    ordinal,
                    total,
                    percent,
                },
            );
        }
    });
    let sent = Closure::<dyn FnMut()>::new(move || {
        state.upload_event(
            key,
            Phase::Uploading {
                ordinal,
                total,
                percent: 100,
            },
        )
    });

    let events = xhr.upload().map_err(|_| UploadError::NETWORK)?;
    events.set_onprogress(Some(progress.as_ref().unchecked_ref()));
    events.set_onload(Some(sent.as_ref().unchecked_ref()));
    let done = Promise::new(&mut |resolve, _| xhr.set_onloadend(Some(&resolve)));
    let _guard = RequestGuard(&xhr, events);

    xhr.send_with_opt_blob(Some(file))
        .map_err(|_| UploadError::NETWORK)?;
    JsFuture::from(done)
        .await
        .map_err(|_| UploadError::NETWORK)?;

    let status = xhr.status().map_err(|_| UploadError::NETWORK)?;
    if !(200..300).contains(&status) {
        let body = if matches!(status, 400 | 413) {
            xhr.response_text().ok().flatten()
        } else {
            None
        };
        return Err(UploadError::from_http(status, body.as_deref()));
    }
    let body = xhr
        .response_text()
        .ok()
        .flatten()
        .ok_or(UploadError::NETWORK)?;
    serde_json::from_str(&body).map_err(|_| UploadError::NETWORK)
}

struct RequestGuard<'a>(&'a XmlHttpRequest, XmlHttpRequestUpload);

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        self.1.set_onload(None);
        self.1.set_onprogress(None);
        self.0.set_onloadend(None);
        // Includes cancellation during logout or reconciliation with the feed.
        if self.0.ready_state() != XmlHttpRequest::DONE {
            let _ = self.0.abort();
        }
    }
}
