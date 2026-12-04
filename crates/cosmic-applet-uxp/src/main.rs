use cosmic_applet_uxp::model::AppletModel;

fn main() {
    tracing_subscriber::fmt::init();
    let model = AppletModel::new();
    let pill = model.pill();
    tracing::info!(label = %pill.label, "cosmic-applet-uxp initialized");
}
