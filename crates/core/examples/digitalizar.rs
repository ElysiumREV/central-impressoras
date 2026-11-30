//! Digitaliza uma página com o primeiro scanner encontrado, sem interface.
//!
//! cargo run -p central-core --example digitalizar -- saida.pdf [dpi] [cinza]

use std::sync::{Arc, atomic::AtomicBool};

use central_core::{ColorMode, ExportFormat, SaneBackend, ScanBackend, ScanSettings, export_scan};

fn main() {
    let mut args = std::env::args().skip(1);
    let output = args.next().unwrap_or_else(|| "digitalizacao.pdf".into());
    let dpi: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(150);
    let gray = args.next().is_some_and(|a| a == "cinza");

    let format = match output.rsplit('.').next() {
        Some("png") => ExportFormat::Png,
        Some("jpg" | "jpeg") => ExportFormat::Jpeg,
        _ => ExportFormat::Pdf,
    };

    let backend = SaneBackend::new();
    println!("Procurando scanners…");
    let devices = backend.devices(false).unwrap_or_else(|e| fail(e));
    for device in &devices {
        println!("  {} [{}]", device.display_name(), device.id);
    }
    let Some(device) = devices.first() else {
        fail("nenhum scanner encontrado");
    };

    let caps = backend.capabilities(&device.id).unwrap_or_else(|e| fail(e));
    println!(
        "Resoluções: {:?} | modos: {:?}",
        caps.resolutions, caps.modes
    );
    let settings = caps.fit(ScanSettings {
        resolution: dpi,
        mode: if gray {
            ColorMode::Gray
        } else {
            ColorMode::Color
        },
        ..ScanSettings::default()
    });
    println!("Digitalizando com {settings:?}");

    let image = backend
        .scan(
            &device.id,
            settings,
            Box::new(|p| eprint!("\r  {:>3.0}%", p * 100.0)),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap_or_else(|e| fail(e));
    eprintln!();
    println!("Imagem: {image:?}");

    let bytes = export_scan(&[image], format).unwrap_or_else(|e| fail(e));
    std::fs::write(&output, &bytes).unwrap_or_else(|e| fail(e));
    println!("Salvo em {output} ({} KB)", bytes.len() / 1024);
}

fn fail(error: impl std::fmt::Display) -> ! {
    eprintln!("erro: {error}");
    std::process::exit(1);
}
