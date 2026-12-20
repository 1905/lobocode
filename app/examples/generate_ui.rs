//! Generate UI data without running backend or lifecycle tests.
#[path = "../tests/fixtures.rs"]
mod fixtures;
fn main() {
    fixtures::write_render_fixtures();
}
