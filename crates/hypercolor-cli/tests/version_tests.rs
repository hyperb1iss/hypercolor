//! The version a product built on this command line reports.

#[test]
fn a_product_reports_its_own_version() {
    let shown = hypercolor_cli::command("9.8.7-rc.6").render_version();
    assert_eq!(shown.trim(), "hypercolor 9.8.7-rc.6");
}
