use dioxus::html::FileData;
use dioxus::prelude::*;

pub(super) fn paste_files(event: &ClipboardEvent) -> Option<(Vec<FileData>, bool)> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::{WebEventExt, WebFileData};
        use web_sys::wasm_bindgen::JsCast;

        let event = event
            .data()
            .try_as_web_event()?
            .dyn_into::<web_sys::ClipboardEvent>()
            .ok()?;
        let data = event.clipboard_data()?;
        let files = data.files()?;
        if files.length() == 0 {
            return None;
        }
        let mut selected = Vec::new();
        for index in 0..files.length() {
            let Some(file) = files.item(index) else {
                continue;
            };
            let Ok(reader) = web_sys::FileReader::new() else {
                continue;
            };
            selected.push(FileData::new(WebFileData::new(file, reader)));
        }
        let types = data.types();
        let has_text = (0..types.length()).any(|index| {
            types
                .get(index)
                .as_string()
                .is_some_and(|kind| kind.starts_with("text/"))
        });
        Some((selected, has_text))
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = event;
        None
    }
}

pub(super) fn drag_has_files(event: &DragEvent) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;

        let Some(event) = event
            .data()
            .try_as_web_event()
            .and_then(|event| event.dyn_into::<web_sys::DragEvent>().ok())
        else {
            return false;
        };
        let Some(data) = event.data_transfer() else {
            return false;
        };
        let types = data.types();
        let typed = (0..types.length()).any(|index| {
            types
                .get(index)
                .as_string()
                .is_some_and(|kind| kind == "Files")
        });
        typed || data.files().is_some_and(|files| files.length() > 0)
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = event;
        false
    }
}

pub(super) fn drag_files(event: &DragEvent) -> Vec<FileData> {
    event.data().data_transfer().files()
}

pub(super) fn drag_left_container(event: &DragEvent) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;

        let Some(event) = event
            .data()
            .try_as_web_event()
            .and_then(|event| event.dyn_into::<web_sys::DragEvent>().ok())
        else {
            return true;
        };
        let Some(current) = event
            .current_target()
            .and_then(|target| target.dyn_into::<web_sys::Node>().ok())
        else {
            return true;
        };
        let Some(related) = event
            .related_target()
            .and_then(|target| target.dyn_into::<web_sys::Node>().ok())
        else {
            return true;
        };
        !current.contains(Some(&related))
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = event;
        true
    }
}
