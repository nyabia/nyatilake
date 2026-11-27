mod api;
mod extensions;
mod live;
mod media_api;
mod mfm_view;
mod models;
mod ui;

#[cfg(feature = "server")]
mod server;

fn main() {
    #[cfg(feature = "server")]
    server::launch();
    #[cfg(not(feature = "server"))]
    dioxus::launch(ui::App);
}
