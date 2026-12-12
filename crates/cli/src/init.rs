//! Self-contained demo with editor hints, available outside the checkout.

use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

use crate::CliError;

const STARTER: &[(&str, &str)] = &[
    (
        "tsconfig.json",
        include_str!("../../../author/tsconfig.json"),
    ),
    ("STUDIO.md", include_str!("SKILL.md")),
    (
        "film.schema.json",
        include_str!("../../../examples/demo/film.schema.json"),
    ),
    ("director.ts", include_str!("../../../author/director.ts")),
    ("framing.ts", include_str!("../../../author/framing.ts")),
    ("technical.ts", include_str!("../../../author/technical.ts")),
    ("kinetic.ts", include_str!("../../../author/kinetic.ts")),
    ("dial.ts", include_str!("../../../author/dial.ts")),
    ("studio.ts", include_str!("../../../author/studio.ts")),
    ("showcase.ts", include_str!("../../../author/showcase.ts")),
    ("gallery.ts", include_str!("../../../author/gallery.ts")),
    (
        "stage.json",
        include_str!("../../../examples/demo/stage.json"),
    ),
    (
        "inbox.svg",
        include_str!("../../../examples/demo/inbox.svg"),
    ),
    (
        "stage.schema.json",
        include_str!("../../../examples/demo/stage.schema.json"),
    ),
    (
        "shots.schema.json",
        include_str!("../../../examples/shots.schema.json"),
    ),
];

pub(super) fn init(dir: &Path) -> Result<(), CliError> {
    fs::create_dir_all(dir)?;
    for (name, data) in STARTER {
        let path = dir.join(name);
        match fs::File::create_new(&path) {
            Ok(mut file) => file.write_all(data.as_bytes())?,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                eprintln!("kept {}", path.display());
            }
            Err(err) => return Err(err.into()),
        }
    }
    println!(
        "studio review \"{}\" -o sheet.png\nstudio stage \"{}\" --frame 84 -o still.png",
        dir.join("technical.ts").display(),
        dir.join("stage.json").display()
    );
    Ok(())
}
