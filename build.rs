use std::path::PathBuf;
use std::{env, fs};
use xdgen::{App, Context, FluentString};

fn main() {
    let id = "io.github.KemonoElite.ArchiveUtility";
    println!("cargo::rerun-if-changed=i18n");
    println!("cargo::rerun-if-changed=res/{id}.desktop");
    println!("cargo::rerun-if-changed=res/{id}.metainfo.xml");
    println!("cargo::rerun-if-env-changed=ARCHIVE_UTILITY_7ZZ");

    let ctx = Context::new("i18n", env::var("CARGO_PKG_NAME").unwrap()).unwrap();
    let app = App::new(FluentString("app-name"))
        .comment(FluentString("comment"))
        .keywords(FluentString("keywords"));
    let output = PathBuf::from("target/xdgen");
    fs::create_dir_all(&output).unwrap();
    fs::write(
        output.join(format!("{id}.desktop")),
        app.expand_desktop(format!("res/{id}.desktop"), &ctx)
            .unwrap(),
    )
    .unwrap();
    fs::write(
        output.join(format!("{id}.metainfo.xml")),
        app.expand_metainfo(format!("res/{id}.metainfo.xml"), &ctx)
            .unwrap(),
    )
    .unwrap();
}
