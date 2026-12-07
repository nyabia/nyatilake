use dioxus::html::FileData;

/// Only canonical originals from the authenticated media route are eligible.
/// A preview, remote proxy, imported placeholder, or arbitrary URL is not.
pub(super) fn stored_image_id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("/media/")?;
    uuid::Uuid::try_parse(id).ok()?;
    Some(id)
}

pub(super) fn same_file(left: &FileData, right: &FileData) -> bool {
    // FileData's PartialEq compares metadata, not the underlying file object.
    std::ptr::addr_eq(left.inner(), right.inner())
}

pub(super) async fn load_owned_image(_url: &str, _max_bytes: u64) -> Option<FileData> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use web_sys::{
            js_sys::{futures::JsFuture, Array},
            wasm_bindgen::JsCast,
            File, FilePropertyBag, FileReader, RequestCache, RequestInit, RequestMode,
            RequestRedirect, Response,
        };

        let id = stored_image_id(_url)?;
        let options = RequestInit::new();
        options.set_mode(RequestMode::SameOrigin);
        options.set_redirect(RequestRedirect::Error);
        options.set_cache(RequestCache::NoStore);
        let response = JsFuture::from(web_sys::window()?.fetch_with_str_and_init(_url, &options))
            .await
            .ok()?
            .dyn_into::<Response>()
            .ok()?;

        if response.status() != 200 {
            return None;
        }
        let headers = response.headers();
        let mime = headers.get("content-type").ok()??;
        let extension = match mime.as_str() {
            "image/png" => "png",
            "image/apng" => "apng",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => return None,
        };
        if headers
            .get("content-length")
            .ok()
            .flatten()
            .and_then(|size| size.parse::<u64>().ok())
            .is_some_and(|size| size > _max_bytes)
        {
            return None;
        }

        let parts = Array::new();
        read_image_parts(response, &parts, _max_bytes).await?;
        let options = FilePropertyBag::new();
        options.set_type(&mime);
        let name = format!("{id}.{extension}");
        let file = File::new_with_u8_array_sequence_and_options(&parts, &name, &options).ok()?;
        let reader = FileReader::new().ok()?;
        Some(FileData::new(dioxus::web::WebFileData::new(file, reader)))
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    None
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
async fn read_image_parts(
    response: web_sys::Response,
    parts: &web_sys::js_sys::Array,
    max_bytes: u64,
) -> Option<()> {
    use web_sys::{
        js_sys::{futures::JsFuture, Reflect, Uint8Array},
        wasm_bindgen::JsCast,
        ReadableStreamDefaultReader,
    };

    let reader = ReadableStreamDefaultReader::new(&response.body()?).ok()?;
    let (done, value) = ("done".into(), "value".into());
    let mut remaining = max_bytes;
    loop {
        let entry = JsFuture::from(reader.read()).await.ok()?;
        if Reflect::get(&entry, &done).ok()?.as_bool()? {
            return (remaining < max_bytes).then_some(());
        }
        let chunk = Reflect::get(&entry, &value)
            .ok()?
            .dyn_into::<Uint8Array>()
            .ok()?;
        // Uint8Array elements are bytes. Avoid sharing the byteLength shim with wasm-streams.
        let Some(next) = remaining.checked_sub(u64::from(chunk.length())) else {
            let _ = reader.cancel();
            return None;
        };
        remaining = next;
        parts.push(&chunk);
    }
}
