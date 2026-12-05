fn main() {
    tracing_subscriber::fmt::init();

    #[cfg(feature = "cosmic-ui")]
    {
        if let Err(e) = cosmic_applet_uxp::cosmic_app::run() {
            tracing::error!(error = %e, "cosmic-applet-uxp exited with error");
        }
        return;
    }

    #[cfg(not(feature = "cosmic-ui"))]
    {
        let model = cosmic_applet_uxp::model::AppletModel::new();
        let pill = model.pill();
        tracing::info!(label = %pill.label, "cosmic-applet-uxp initialized (headless)");
    }
}
