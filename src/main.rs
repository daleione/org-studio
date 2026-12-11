#[cfg(not(target_os = "ios"))]
mod desktop;

fn main() {
    org_studio::settings::initialize_application_profile();
    #[cfg(target_os = "ios")]
    org_studio::ios::run();
    #[cfg(not(target_os = "ios"))]
    desktop::run();
}
