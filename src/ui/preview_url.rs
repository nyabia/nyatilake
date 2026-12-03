use dioxus::html::FileData;
use std::rc::Rc;

#[derive(PartialEq)]
pub(super) struct PreviewUrl(pub(super) String);

impl PreviewUrl {
    pub(super) fn for_file(_file: &FileData) -> Option<Rc<Self>> {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            let file = _file.inner().downcast_ref::<web_sys::File>()?;
            let url = web_sys::Url::create_object_url_with_blob(file).ok()?;
            Some(Rc::new(Self(url)))
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        None
    }
}

impl Drop for PreviewUrl {
    fn drop(&mut self) {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if self.0.starts_with("blob:") {
            let _ = web_sys::Url::revoke_object_url(&self.0);
        }
    }
}
