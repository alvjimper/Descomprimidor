#![windows_subsystem = "windows"]
use app::App;
use eframe::egui;

fn main() {
    let _ = aislamiento::protegerse();
    let opciones = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Descomprimidor")
            .with_icon(egui::IconData {
                rgba: include_bytes!("../../../recursos/icono-64.rgba").to_vec(),
                width: 64,
                height: 64,
            })
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    let r = eframe::run_native(
        "Descomprimidor",
        opciones,
        Box::new(|cc| {
            let mut app = App::nueva(&cc.egui_ctx, App::carpeta_de_datos());
            app.con_dialogos(cc);
            // «Abrir con» entrega la ruta como primer argumento.
            if let Some(ruta) = std::env::args_os().nth(1) {
                app.abrir_ruta(ruta.into());
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = r {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Descomprimidor")
            .set_description(format!("No se pudo crear la ventana: {e}"))
            .show();
    }
}
