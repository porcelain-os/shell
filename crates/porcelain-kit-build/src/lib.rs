//! For an app's `build.rs`: compiles its window together with Porcelain's design kit.
//!
//! ```no_run
//! porcelain_kit_build::compile("ui/app.slint");
//! ```
//!
//! In the Slint file, `import { Button } from "@porcelain";` then gives every element, and
//! `import { Tokens, Colors } from "@porcelain-tokens";` the design values.

use std::collections::HashMap;
use std::path::Path;

/// Compiles `file` (relative to the app's folder). Panics with Slint's own message if it's wrong.
pub fn compile(file: &str) {
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../porcelain-kit/ui");
    let tokens = Path::new(porcelain_theme::SLINT_DIR).join("tokens.slint");
    // Slint tells cargo about the files it reads; a new file in the kit counts too.
    println!("cargo:rerun-if-changed={}", kit.display());
    let config = slint_build::CompilerConfiguration::new()
        .with_library_paths(HashMap::from([
            ("porcelain".to_string(), kit.join("porcelain.slint")),
            ("porcelain-tokens".to_string(), tokens),
        ]))
        .with_style("fluent".into());
    slint_build::compile_with_config(file, config).expect("the window compiles");
}
