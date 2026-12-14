use dioxus::html::FileData;

pub(super) fn stored_image_id(url: &str) -> Option<&str> {
    let id = if let Some(id) = url.strip_prefix("/media/") {
        id
    } else {
        let path = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))?;
        let (_, key) = path.rsplit_once("/attachments/")?;
        let (id, extension) = key.rsplit_once('.')?;
        if !matches!(extension, "png" | "jpg" | "webp" | "gif" | "apng") {
            return None;
        }
        id
    };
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
        use web_sys::{js_sys::Array, File, FilePropertyBag, FileReader};

        // Follow only the instance's own storage redirect, never an input host.
        let id = stored_image_id(_url)?;
        let response = super::shared::fetch_media(&format!("/media/{id}")).await?;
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

#[cfg(test)]
mod tests {
    use super::stored_image_id;

    #[test]
    fn only_originals_identify_a_crop_source() {
        let id = "87bbc460-5d3d-4104-b7c3-5c5ab5c9e11f";
        let base = "https://objects.example/bucket/prefix/attachments";
        assert_eq!(stored_image_id(&format!("/media/{id}")), Some(id));
        assert_eq!(stored_image_id(&format!("{base}/{id}.webp")), Some(id));
        for url in [
            format!("/remote-media/{id}"),
            format!("/media/{id}/preview"),
            format!("{base}/{id}-preview.webp"),
            format!("{base}/{id}.mp4"),
            format!("{base}/{id}.webp?other"),
        ] {
            assert_eq!(stored_image_id(&url), None);
        }
    }
}
