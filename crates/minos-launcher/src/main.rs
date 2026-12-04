use minos_launcher::state::LauncherMachine;

fn main() {
    tracing_subscriber::fmt::init();
    let machine = LauncherMachine::new();
    tracing::info!(phase = ?machine.phase, "minos-launcher initialized");
}
