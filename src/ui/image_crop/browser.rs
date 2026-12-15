use super::{
    format::Header,
    geometry::{Aspect, Point, Rect, Selection, Size, MAX_ZOOM, MIN_ZOOM},
    CropActions, CropTarget, Message,
};
use dioxus::{html::FileData, prelude::*};
use std::rc::Rc;
use web_sys::{
    js_sys::{futures::JsFuture, Array, Promise, Uint8Array},
    wasm_bindgen::{JsCast, JsValue},
    Blob, CanvasRenderingContext2d, File, FilePropertyBag, FileReader, HtmlCanvasElement,
    HtmlElement, ImageBitmap, ImageBitmapOptions, ImageOrientation, ResizeQuality,
};

// Bound both compressed input and decoded backing stores before browser decoding.
// At most 64 MiB of RGBA source, 9 MiB of preview and 16 MiB of output canvas.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SOURCE_SIDE: u32 = 8192;
const MAX_SOURCE_PIXELS: u64 = 16_000_000;
const PREVIEW_SIDE: f64 = 1536.0;
const HEADER_PREFIX_BYTES: f64 = 64.0 * 1024.0;

#[derive(PartialEq)]
struct Source {
    bitmap: ImageBitmap,
    size: Size,
    animated: bool,
}

async fn inspect(file: &File) -> Option<Header> {
    if file.size() > HEADER_PREFIX_BYTES {
        let prefix = file.slice_with_f64_and_f64(0.0, HEADER_PREFIX_BYTES).ok()?;
        let bytes = JsFuture::from(prefix.array_buffer()).await.ok()?;
        if let Some(header) = Header::read(&Uint8Array::new(&bytes).to_vec()) {
            return Some(header);
        }
    }
    let bytes = JsFuture::from(file.array_buffer()).await.ok()?;
    Header::read(&Uint8Array::new(&bytes).to_vec())
}

impl Source {
    async fn decode(file: &FileData) -> Result<Self, Message> {
        let file = file
            .inner()
            .downcast_ref::<File>()
            .ok_or(Message::CropUnavailable)?;
        if file.size() > MAX_SOURCE_BYTES as f64 {
            return Err(Message::CropSourceTooLarge);
        }
        let header = inspect(file).await.ok_or(Message::CropUnavailable)?;
        if !header.size.fits(MAX_SOURCE_SIDE, MAX_SOURCE_PIXELS) {
            return Err(Message::CropSourceTooLarge);
        }

        // ImageBitmap decodes the default/first image of an animation. Using the
        // same oriented bitmap for preview and export applies EXIF exactly once.
        let options = ImageBitmapOptions::new();
        options.set_image_orientation(ImageOrientation::FromImage);
        let decode = web_sys::window()
            .ok_or(Message::CropUnavailable)?
            .create_image_bitmap_with_blob_and_image_bitmap_options(file, &options)
            .map_err(|_| Message::CropUnavailable)?;
        let bitmap = JsFuture::from(decode)
            .await
            .map_err(|_| Message::CropUnavailable)?
            .dyn_into::<ImageBitmap>()
            .map_err(|_| Message::CropUnavailable)?;
        let size = Size::new(bitmap.width(), bitmap.height());
        if !size.fits(MAX_SOURCE_SIDE, MAX_SOURCE_PIXELS) {
            bitmap.close();
            return Err(Message::CropSourceTooLarge);
        }
        Ok(Self {
            bitmap,
            size,
            animated: header.animated,
        })
    }

    fn draw(&self, canvas: &HtmlCanvasElement, rect: Rect, out: Size) -> Result<(), JsValue> {
        canvas.set_width(out.w);
        canvas.set_height(out.h);
        let ctx = canvas
            .get_context("2d")?
            .ok_or(JsValue::UNDEFINED)?
            .dyn_into::<CanvasRenderingContext2d>()?;
        ctx.draw_image_with_image_bitmap_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
            &self.bitmap,
            f64::from(rect.x),
            f64::from(rect.y),
            f64::from(rect.size.w),
            f64::from(rect.size.h),
            0.0,
            0.0,
            f64::from(out.w),
            f64::from(out.h),
        )
    }

    fn preview(&self, canvas: &HtmlCanvasElement) -> Result<(), JsValue> {
        let scale = (PREVIEW_SIDE / f64::from(self.size.w.max(self.size.h))).min(1.0);
        self.draw(
            canvas,
            Rect {
                x: 0,
                y: 0,
                size: self.size,
            },
            self.size.scaled(scale),
        )
    }

    async fn encode(
        &self,
        rect: Rect,
        out: Size,
        name: &str,
        max_bytes: u64,
    ) -> Result<FileData, Message> {
        let canvas = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|doc| doc.create_element("canvas").ok())
            .and_then(|el| el.dyn_into::<HtmlCanvasElement>().ok())
            .ok_or(Message::CropEncodeFailed)?;
        if out == rect.size {
            self.draw(&canvas, rect, out)
                .map_err(|_| Message::CropEncodeFailed)?;
        } else {
            self.draw_resized_crop(&canvas, rect, out)
                .await
                .map_err(|_| Message::CropEncodeFailed)?;
        }

        let promise = Promise::new(&mut |resolve, reject| {
            if let Err(error) = canvas.to_blob_with_type(&resolve, "image/png") {
                let _ = reject.call1(&JsValue::UNDEFINED, &error);
            }
        });
        let blob = JsFuture::from(promise)
            .await
            .map_err(|_| Message::CropEncodeFailed)?
            .dyn_into::<Blob>()
            .map_err(|_| Message::CropEncodeFailed)?;
        if blob.size() > max_bytes as f64 {
            return Err(Message::CropResultTooLarge);
        }

        let parts = Array::new();
        parts.push(&blob);
        let properties = FilePropertyBag::new();
        properties.set_type("image/png");
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let file = File::new_with_blob_sequence_and_options(
            &parts,
            &format!("{stem}-crop.png"),
            &properties,
        )
        .map_err(|_| Message::CropEncodeFailed)?;
        let reader = FileReader::new().map_err(|_| Message::CropEncodeFailed)?;
        Ok(FileData::new(dioxus::web::WebFileData::new(file, reader)))
    }

    async fn draw_resized_crop(
        &self,
        canvas: &HtmlCanvasElement,
        rect: Rect,
        out: Size,
    ) -> Result<(), JsValue> {
        // Crop before resampling so the interpolation cannot sample pixels
        // on the dimmed side of an edge (as drawImage's source rect can).
        let options = ImageBitmapOptions::new();
        options.set_resize_width(out.w);
        options.set_resize_height(out.h);
        options.set_resize_quality(ResizeQuality::High);
        let window = web_sys::window().ok_or(JsValue::UNDEFINED)?;
        let cropped = JsFuture::from(window.create_image_bitmap_with_image_bitmap_and_a_sx_and_a_sy_and_a_sw_and_a_sh_and_a_options(
            &self.bitmap, rect.x as i32, rect.y as i32, rect.size.w as i32, rect.size.h as i32, &options,
        )?).await?.dyn_into::<ImageBitmap>()?;
        let result = draw_resized(canvas, &cropped, out);
        cropped.close();
        result
    }
}

fn draw_resized(
    canvas: &HtmlCanvasElement,
    bitmap: &ImageBitmap,
    out: Size,
) -> Result<(), JsValue> {
    canvas.set_width(out.w);
    canvas.set_height(out.h);
    let ctx = canvas
        .get_context("2d")?
        .ok_or(JsValue::UNDEFINED)?
        .dyn_into::<CanvasRenderingContext2d>()?;
    ctx.draw_image_with_image_bitmap_and_dw_and_dh(
        bitmap,
        0.0,
        0.0,
        f64::from(out.w),
        f64::from(out.h),
    )
}

impl Drop for Source {
    fn drop(&mut self) {
        self.bitmap.close();
    }
}

/// A locally stored wallpaper reuses the bounded raster decoder and its
/// EXIF-oriented first frame. No original file bytes or metadata are saved.
pub(in crate::ui) async fn background_data_url(
    file: &FileData,
    max_chars: usize,
) -> Result<String, Message> {
    let source = Source::decode(file)
        .await
        .map_err(|message| match message {
            Message::CropSourceTooLarge => Message::SettingsBackgroundTooLarge,
            _ => Message::SettingsBackgroundUnsupported,
        })?;
    encode_background(&source, max_chars)
        .map_err(|_| Message::SettingsBackgroundUnsupported)?
        .ok_or(Message::SettingsBackgroundTooLarge)
}

fn encode_background(source: &Source, max_chars: usize) -> Result<Option<String>, JsValue> {
    let canvas = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.create_element("canvas").ok())
        .and_then(|el| el.dyn_into::<HtmlCanvasElement>().ok())
        .ok_or(JsValue::UNDEFINED)?;
    source.preview(&canvas)?;
    let ctx = canvas
        .get_context("2d")?
        .ok_or(JsValue::UNDEFINED)?
        .dyn_into::<CanvasRenderingContext2d>()?;
    ctx.set_global_composite_operation("destination-over")?;
    ctx.set_fill_style_str("#ffffff");
    ctx.fill_rect(
        0.0,
        0.0,
        f64::from(canvas.width()),
        f64::from(canvas.height()),
    );

    for quality in [0.78, 0.52] {
        let data = canvas
            .to_data_url_with_type_and_encoder_options("image/jpeg", &JsValue::from_f64(quality))?;
        if data.len() <= max_chars {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

const SQUARE: Aspect = Aspect::Fixed(Size::new(1, 1));
const BANNER: Aspect = Aspect::Fixed(Size::new(3, 1));
const STANDARD: Aspect = Aspect::Fixed(Size::new(4, 3));
const WIDE: Aspect = Aspect::Fixed(Size::new(16, 9));

fn fixed_aspect(target: CropTarget) -> Option<Aspect> {
    match target {
        CropTarget::Avatar => Some(SQUARE),
        CropTarget::Banner => Some(BANNER),
        CropTarget::Attachment => None,
    }
}

#[component]
pub(super) fn EditorBody(
    file: FileData,
    target: CropTarget,
    max_bytes: u64,
    on_finish: EventHandler<Option<FileData>>,
) -> Element {
    let mut decoded = use_signal(|| None);
    use_future({
        let file = file.clone();
        move || {
            let file = file.clone();
            async move {
                decoded.set(Some(Source::decode(&file).await.map(Rc::new)));
            }
        }
    });

    let state = decoded.read();
    let status = match &*state {
        Some(Ok(source))
            if fixed_aspect(target).is_none_or(|aspect| aspect.available(source.size)) =>
        {
            return rsx! { Workbench { file, target, max_bytes, source: source.clone(), on_finish } };
        }
        Some(Ok(_)) => Message::CropRatioUnavailable,
        Some(Err(message)) => *message,
        None => Message::CropLoading,
    };
    let animated = matches!(&*state, Some(Ok(source)) if source.animated);
    rsx! {
        p { class: "crop-note", role: "status", {status.text()} }
        CropActions { file, max_bytes, animated, on_finish }
    }
}

#[component]
fn Workbench(
    file: FileData,
    target: CropTarget,
    max_bytes: u64,
    source: Rc<Source>,
    on_finish: EventHandler<Option<FileData>>,
) -> Element {
    let size = source.size;
    let animated = source.animated;
    let selection =
        use_signal(|| Selection::new(size, fixed_aspect(target).unwrap_or(Aspect::Original)));
    let preview_ready = use_signal(|| None);
    let mut encoding = use_signal(|| false);
    let mut error = use_signal(|| None::<Message>);
    let crop = selection();
    let output = crop.aspect.output(crop.rect.size, max_bytes);

    let apply_label = if animated {
        Message::CropApplyFrame
    } else {
        Message::CropApply
    };
    let apply = rsx! {
        button {
            r#type: "button", "data-crop-action": "apply",
            disabled: encoding() || preview_ready() != Some(true) || output.is_none(),
            onclick: {
                let name = file.name();
                let source = source.clone();
                move |_| {
                    if *encoding.peek() { return; }
                    let crop = *selection.peek();
                    let Some(out) = crop.aspect.output(crop.rect.size, max_bytes) else { return; };
                    encoding.set(true);
                    error.set(None);
                    let source = source.clone();
                    let name = name.clone();
                    spawn(async move {
                        match source.encode(crop.rect, out, &name, max_bytes).await {
                            Ok(file) => on_finish.call(Some(file)),
                            Err(message) => {
                                encoding.set(false);
                                error.set(Some(message));
                            }
                        }
                    });
                }
            },
            {if encoding() { Message::CropEncoding } else { apply_label }.text()}
        }
    };

    rsx! {
        if animated { p { class: "crop-note", {Message::CropAnimation.text()} } }
        div { class: "crop-layout",
            Stage { source, selection, preview_ready, disabled: encoding() }
            Controls { size, target, selection, disabled: encoding() }
        }
        if preview_ready() == Some(false) {
            p { role: "alert", class: "crop-error", {Message::CropUnavailable.text()} }
        } else if let Some(message) = error().or(output.is_none().then_some(Message::CropResultTooLarge)) {
            p { role: "alert", class: "crop-error", {message.text()} }
        }
        if let Some(out) = output {
            p { class: "crop-note", "data-crop-output": "{out.w}x{out.h}",
                {crate::ui::i18n::crop_output_size(out.w, out.h, out != crop.rect.size)}
            }
        }
        CropActions { file, max_bytes, animated, on_finish, apply }
    }
}

#[derive(Clone, Copy)]
struct Drag {
    pointer: i32,
    offset: Point,
    resize: bool,
}

fn source_point(event: &PointerEvent, element: &HtmlElement, size: Size) -> Option<Point> {
    let bounds = element.get_bounding_client_rect();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let p = event.client_coordinates();
    Some(Point { x: p.x, y: p.y }.in_source(
        Point {
            x: bounds.left(),
            y: bounds.top(),
        },
        bounds.width(),
        bounds.height(),
        size,
    ))
}

fn start_drag(event: &PointerEvent, element: Option<&HtmlElement>, size: Size) -> Option<Point> {
    let el = element?;
    if event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) {
        return None;
    }
    let point = source_point(event, el, size)?;
    el.set_pointer_capture(event.pointer_id()).ok()?;
    event.prevent_default();
    let _ = el.focus();
    Some(point)
}

#[component]
fn Stage(
    source: Rc<Source>,
    mut selection: Signal<Selection>,
    mut preview_ready: Signal<Option<bool>>,
    disabled: bool,
) -> Element {
    let mut stage = use_signal(|| None::<HtmlElement>);
    let mut drag = use_signal(|| None::<Drag>);
    let size = source.size;
    let ratio = f64::from(size.w) / f64::from(size.h);
    let crop = selection();
    let rect = crop.rect;
    let [x, y, w, h] = rect.percentages(size);
    let end_drag = move |event: PointerEvent| {
        let active = drag
            .peek()
            .is_some_and(|drag| drag.pointer == event.pointer_id());
        if active {
            drag.set(None);
        }
    };

    rsx! {
        div { class: "crop-stage-area",
            div {
                class: "crop-stage", role: "group", tabindex: 0,
                style: "--crop-stage-ratio:{ratio}",
                aria_label: Message::CropStage.text(),
                "data-source-size": "{size.w}x{size.h}",
                onmounted: move |event: MountedEvent| {
                    stage.set(event.data().downcast::<web_sys::Element>()
                        .and_then(|el| el.dyn_ref::<HtmlElement>()).cloned());
                },
                onpointerdown: move |event: PointerEvent| {
                    if disabled || drag.peek().is_some() { return; }
                    let Some(point) = start_drag(&event, stage.peek().as_ref(), size) else { return; };
                    let mut crop = selection.write();
                    let center = crop.rect.center();
                    let offset = if crop.rect.contains(point) {
                        Point { x: center.x - point.x, y: center.y - point.y }
                    } else {
                        crop.center_at(point);
                        Point { x: 0.0, y: 0.0 }
                    };
                    drag.set(Some(Drag { pointer: event.pointer_id(), offset, resize: false }));
                },
                onpointermove: move |event: PointerEvent| {
                    if disabled { return; }
                    let Some(active) = *drag.peek() else { return; };
                    if active.pointer != event.pointer_id() { return; }
                    let stage = stage.peek();
                    let Some(point) = stage.as_ref().and_then(|el| source_point(&event, el, size)) else { return; };
                    let point = Point { x: point.x + active.offset.x, y: point.y + active.offset.y };
                    let mut crop = selection.write();
                    if active.resize { crop.resize_free_to(point); } else { crop.center_at(point); }
                },
                onpointerup: end_drag,
                onpointercancel: end_drag,
                onlostpointercapture: end_drag,
                onkeydown: move |event: KeyboardEvent| {
                    if !disabled && adjust_with_key(&event, selection) { event.prevent_default(); }
                },
                canvas {
                    aria_hidden: true,
                    onmounted: move |event: MountedEvent| {
                        let ok = event.data().downcast::<web_sys::Element>()
                            .and_then(|el| el.dyn_ref::<HtmlCanvasElement>())
                            .is_some_and(|canvas| source.preview(canvas).is_ok());
                        preview_ready.set(Some(ok));
                    },
                }
                div {
                    class: "crop-selection", aria_hidden: true,
                    "data-crop-rect": "{rect.x},{rect.y},{rect.size.w},{rect.size.h}",
                    style: "left:{x}%;top:{y}%;width:{w}%;height:{h}%",
                    if crop.aspect == Aspect::Free {
                        div {
                            class: "crop-resize-handle",
                            "data-crop-handle": "bottom-right",
                            onpointerdown: move |event: PointerEvent| {
                                event.stop_propagation();
                                if disabled || drag.peek().is_some() { return; }
                                let Some(point) = start_drag(&event, stage.peek().as_ref(), size) else { return; };
                                let rect = selection.peek().rect;
                                let offset = Point {
                                    x: f64::from(rect.x + rect.size.w) - point.x,
                                    y: f64::from(rect.y + rect.size.h) - point.y,
                                };
                                drag.set(Some(Drag { pointer: event.pointer_id(), offset, resize: true }));
                            },
                        }
                    }
                }
            }
            p { class: "crop-note", {Message::CropMoveHint.text()} }
        }
    }
}

fn adjust_with_key(event: &KeyboardEvent, mut selection: Signal<Selection>) -> bool {
    let modifiers = event.modifiers();
    if !(modifiers - Modifiers::SHIFT).is_empty() {
        return false;
    }
    let step = if modifiers.contains(Modifiers::SHIFT) {
        10.0
    } else {
        1.0
    };
    let mut crop = selection.write();
    let mut center = crop.rect.center();
    match event.key() {
        Key::ArrowLeft => center.x -= step,
        Key::ArrowRight => center.x += step,
        Key::ArrowUp => center.y -= step,
        Key::ArrowDown => center.y += step,
        Key::Character(key) if key == "+" || key == "=" => {
            let zoom = crop.zoom + 10;
            crop.set_zoom(zoom);
            return true;
        }
        Key::Character(key) if key == "-" => {
            let zoom = crop.zoom - 10;
            crop.set_zoom(zoom);
            return true;
        }
        _ => return false,
    }
    crop.center_at(center);
    true
}

const RATIOS: [(Aspect, &str); 5] = [
    (Aspect::Original, "original"),
    (SQUARE, "1:1"),
    (STANDARD, "4:3"),
    (WIDE, "16:9"),
    (Aspect::Free, "free"),
];

#[component]
fn Controls(
    size: Size,
    target: CropTarget,
    mut selection: Signal<Selection>,
    disabled: bool,
) -> Element {
    let crop = selection();
    let rect = crop.rect;
    let max_x = size.w - rect.size.w;
    let max_y = size.h - rect.size.h;
    let selected = RATIOS
        .iter()
        .find(|(aspect, _)| *aspect == crop.aspect)
        .map_or("", |(_, id)| *id);

    rsx! {
        div { class: "crop-controls",
            if target == CropTarget::Attachment {
                label {
                    {Message::CropRatio.text()}
                    select {
                        "data-crop-control": "aspect", value: selected, disabled,
                        onchange: move |event: FormEvent| {
                            let value = event.value();
                            if let Some((aspect, _)) = RATIOS.iter().find(|(aspect, id)| *id == value && aspect.available(size)) {
                                selection.write().set_aspect(*aspect);
                            }
                        },
                        for (aspect, id) in RATIOS {
                            option { value: id, disabled: !aspect.available(size),
                                {match aspect {
                                    Aspect::Original => Message::CropRatioOriginal.text(),
                                    Aspect::Free => Message::CropRatioFree.text(),
                                    _ => id.to_owned(),
                                }}
                            }
                        }
                    }
                }
            } else {
                p { class: "crop-note", {Message::CropRatio.text()} " · "
                    {if target == CropTarget::Avatar { "1:1" } else { "3:1" }}
                }
            }
            Slider { id: "zoom", label: Message::CropZoom.text(), min: MIN_ZOOM, max: MAX_ZOOM,
                number: crop.zoom, unit: "%", disabled, on_change: move |value| selection.write().set_zoom(value) }
            if crop.aspect == Aspect::Free {
                Slider { id: "width", label: Message::CropWidth.text(), min: 1, max: size.w,
                    number: rect.size.w, unit: "px", disabled, on_change: move |w| {
                        let h = selection.peek().rect.size.h;
                        selection.write().set_free_size(Size::new(w, h));
                    } }
                Slider { id: "height", label: Message::CropHeight.text(), min: 1, max: size.h,
                    number: rect.size.h, unit: "px", disabled, on_change: move |h| {
                        let w = selection.peek().rect.size.w;
                        selection.write().set_free_size(Size::new(w, h));
                    } }
            }
            Slider { id: "x", label: Message::CropMoveX.text(), min: 0, max: max_x,
                number: rect.x, unit: "px", disabled, on_change: move |x| {
                    let mut crop = selection.write();
                    let mut center = crop.rect.center();
                    center.x = f64::from(x) + f64::from(crop.rect.size.w) / 2.0;
                    crop.center_at(center);
                } }
            Slider { id: "y", label: Message::CropMoveY.text(), min: 0, max: max_y,
                number: rect.y, unit: "px", disabled, on_change: move |y| {
                    let mut crop = selection.write();
                    let mut center = crop.rect.center();
                    center.y = f64::from(y) + f64::from(crop.rect.size.h) / 2.0;
                    crop.center_at(center);
                } }
        }
    }
}

#[component]
fn Slider(
    id: &'static str,
    label: String,
    min: u32,
    max: u32,
    number: u32,
    unit: &'static str,
    disabled: bool,
    on_change: EventHandler<u32>,
) -> Element {
    rsx! {
        label {
            span { "{label}", span { aria_hidden: true, "{number}{unit}" } }
            input {
                r#type: "range", "data-crop-control": id,
                min: "{min}", max: "{max}", value: "{number}", step: "1",
                aria_valuetext: "{number}{unit}", disabled: disabled || min == max,
                oninput: move |event: FormEvent| {
                    if let Ok(value) = event.value().parse() { on_change.call(value); }
                },
            }
        }
    }
}
