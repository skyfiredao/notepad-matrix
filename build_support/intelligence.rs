use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use serde_json::Value;

pub fn generate(manifest: &Path, out: &Path) -> Result<(), Box<dyn Error>> {
    println!(
        "cargo:rerun-if-changed={}",
        manifest.join("build_support/intelligence.rs").display()
    );
    let resources = manifest.join("assets/intelligence");
    let destination = out.join("intelligence");
    fs::create_dir_all(&destination)?;
    let api_path = resources.join("apis.json");
    println!("cargo:rerun-if-changed={}", api_path.display());
    let api_json: Value = serde_json::from_slice(&fs::read(&api_path)?)?;
    let apis = api_json
        .as_object()
        .ok_or_else(|| invalid("API catalog must be an object"))?;
    let mut generated = String::from("const BUNDLED_APIS: &[(&str, &[u8])] = &[\n");
    for (index, (key, value)) in apis.iter().enumerate() {
        validate_node(value).map_err(|error| invalid(format!("API {key}: {error}")))?;
        let children = value["children"]
            .as_array()
            .ok_or_else(|| invalid(format!("missing API children: {key}")))?;
        for word in children.iter().filter(|node| node["tag"] == "KeyWord") {
            if word["attributes"]["name"].as_str().unwrap_or("").is_empty() {
                return Err(invalid(format!("missing API keyword name: {key}")).into());
            }
        }
        let filename = format!("api-{index}.json.deflate");
        let raw = serde_json::to_vec(value)?;
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        io::Write::write_all(&mut encoder, &raw)?;
        fs::write(destination.join(&filename), encoder.finish()?)?;
        writeln!(
            generated,
            "    ({key:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/intelligence/{filename}\"))),"
        )?;
    }
    generated.push_str("];\n");
    for (source, constant) in [
        ("parsers.json", "BUNDLED_PARSERS"),
        ("overrides.json", "BUNDLED_ASSOCIATIONS"),
    ] {
        let path = resources.join(source);
        println!("cargo:rerun-if-changed={}", path.display());
        let value: Value = serde_json::from_slice(&fs::read(&path)?)?;
        if source == "parsers.json" {
            let parsers = value
                .as_object()
                .ok_or_else(|| invalid("parser catalog must be an object"))?;
            for (key, parser) in parsers {
                validate_node(&parser["definition"])
                    .map_err(|error| invalid(format!("parser {key}: {error}")))?;
            }
        } else {
            validate_node(&value)?;
        }
        let raw = serde_json::to_vec(&value)?;
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        io::Write::write_all(&mut encoder, &raw)?;
        let packed_name = format!("{source}.deflate");
        fs::write(destination.join(&packed_name), encoder.finish()?)?;
        writeln!(
            generated,
            "const {constant}: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/intelligence/{packed_name}\"));"
        )?;
    }
    fs::write(out.join("intelligence_generated.rs"), generated)?;
    Ok(())
}

fn validate_node(value: &Value) -> Result<(), io::Error> {
    let tag = value["tag"]
        .as_str()
        .ok_or_else(|| invalid("missing definition tag"))?;
    let attributes = value["attributes"]
        .as_object()
        .ok_or_else(|| invalid(format!("missing attributes: {tag}")))?;
    for (key, value) in attributes {
        if !value.is_string() {
            return Err(invalid(format!("non-string attribute: {tag}/{key}")));
        }
    }
    let children = value["children"]
        .as_array()
        .ok_or_else(|| invalid(format!("missing children: {tag}")))?;
    for child in children {
        validate_node(child)?;
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
