//! Lista impressoras e trabalhos do CUPS local, sem interface gráfica.
//!
//! cargo run -p central-core --example listar

use central_core::{CupsBackend, JobFilter, PrintBackend};

fn main() {
    let backend = CupsBackend::local();

    println!("== Impressoras ==");
    match backend.printers() {
        Ok(printers) if printers.is_empty() => println!("(nenhuma)"),
        Ok(printers) => {
            for p in printers {
                println!(
                    "{}{} [{}] — {} | uuid={:?} | motivos={:?}",
                    if p.is_default { "* " } else { "  " },
                    p.display_name,
                    p.queue,
                    p.state.label(),
                    p.uuid,
                    p.state_reasons,
                );
            }
        }
        Err(e) => eprintln!("erro: {e}"),
    }

    for (titulo, filtro) in [
        ("Pendentes", JobFilter::Active),
        ("Histórico", JobFilter::Finished),
    ] {
        println!("\n== {titulo} ==");
        match backend.jobs(filtro) {
            Ok(jobs) if jobs.is_empty() => println!("(nenhum)"),
            Ok(jobs) => {
                for j in jobs.iter().take(10) {
                    println!(
                        "  #{} {} — {} ({}) páginas={:?}",
                        j.id,
                        j.title,
                        j.state.label(),
                        j.queue,
                        j.pages
                    );
                }
            }
            Err(e) => eprintln!("erro: {e}"),
        }
    }
}
