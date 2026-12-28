#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(any(windows, test))]
mod console_screen;
mod desktop;
mod games;
mod ggntw;
mod jobs;
mod settings;
mod steamcmd;
mod util;
#[cfg(windows)]
mod windows;
mod workshop_api;

use std::error::Error;

fn main() -> eframe::Result<()> {
    let project = util::project_dir();
    let settings = settings::Settings::load(&project);
    #[cfg(not(windows))]
    desktop::install_integration(&project);

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title(desktop::APP_NAME)
        .with_app_id(desktop::APP_ID)
        .with_inner_size([settings.window_width as f32, settings.window_height as f32])
        .with_min_inner_size([880.0, 600.0]);
    if let Some(icon) = desktop::icon_data() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    let result = eframe::run_native(
        desktop::APP_NAME,
        options,
        Box::new(
            move |cc: &eframe::CreationContext<'_>| -> Result<
                Box<dyn eframe::App>,
                Box<dyn Error + Send + Sync>,
            > { Ok(Box::new(app::WorkshopApp::new(cc, project, settings))) },
        ),
    );
    // Without a console the error would otherwise go unseen.
    #[cfg(windows)]
    if let Err(error) = &result {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title(desktop::APP_NAME)
            .set_description(format!("WorkshopDL could not open its window: {error}"))
            .show();
    }
    result
}
