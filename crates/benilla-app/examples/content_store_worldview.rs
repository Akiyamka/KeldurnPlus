//! Run the existing offline world viewer with the player's feature set.

fn main() -> benilla_app::AppExit {
    benilla_app::run_worldview(benilla_app::BuildId::default())
}
