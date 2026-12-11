//! Compile the icons that `prepare.sh` collected into a GResource.

fn main() {
    glib_build_tools::compile_resources(
        &["icons"],
        "icons/icons.gresource.xml",
        "balun-icons.gresource",
    );
}
