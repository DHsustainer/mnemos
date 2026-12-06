//! ¿Está el equipo funcionando con batería?
//!
//! La consolidación es lo único caro que hace Mnemos: un ciclo pone el LLM local en la
//! GPU a ~70 W durante minutos. Medido en un portátil de 60 Wh, un día de uso intenso
//! costaba ~20 % de batería solo en destilar. Con batería se aplaza: nada se pierde,
//! porque los episodios esperan sin caducar hasta que se destilan.
//!
//! Solo Linux sabe responder (`/sys/class/power_supply`). En el resto de sistemas, y en
//! cualquier caso dudoso, la respuesta es «no»: un sobremesa sin batería, o un sistema
//! que no expone el dato, nunca debe quedarse sin consolidar.

use std::path::Path;

/// `true` solo si hay una batería que se está **descargando**.
pub fn on_battery() -> bool {
    on_battery_at(Path::new("/sys/class/power_supply"))
}

/// Mira el estado de las baterías bajo `root`. Se fija en si la batería se descarga y
/// no en el cargador, porque los cargadores se llaman distinto en cada equipo (`AC`,
/// `ACAD`, `ADP1`, una fuente USB-C…) y uno USB-C puede no declararse como `Mains`.
pub fn on_battery_at(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let dir = entry.path();
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        // `scope = Device`: la batería de un periférico (ratón, auriculares), no la del
        // equipo.
        read("type") == "Battery" && read("scope") != "Device" && read("status") == "Discharging"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(root: &Path, name: &str, kind: &str, status: Option<&str>) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
        if let Some(s) = status {
            std::fs::write(dir.join("status"), format!("{s}\n")).unwrap();
        }
    }

    #[test]
    fn discharging_battery_means_on_battery() {
        let d = tempfile::TempDir::new().unwrap();
        supply(d.path(), "ACAD", "Mains", None);
        supply(d.path(), "BAT1", "Battery", Some("Discharging"));
        assert!(on_battery_at(d.path()));
    }

    #[test]
    fn plugged_in_is_not_on_battery() {
        for status in ["Charging", "Full", "Not charging"] {
            let d = tempfile::TempDir::new().unwrap();
            supply(d.path(), "BAT1", "Battery", Some(status));
            assert!(!on_battery_at(d.path()), "con {status} hay cargador");
        }
    }

    /// Un sobremesa, o un sistema sin `/sys`: consolidar siempre.
    #[test]
    fn no_battery_or_no_data_is_never_on_battery() {
        let d = tempfile::TempDir::new().unwrap();
        assert!(!on_battery_at(d.path()));
        assert!(!on_battery_at(&d.path().join("no-existe")));
    }

    /// Un ratón inalámbrico se descarga siempre; eso no dice nada del portátil.
    #[test]
    fn a_peripheral_battery_does_not_count() {
        let d = tempfile::TempDir::new().unwrap();
        supply(d.path(), "hidpp_battery_0", "Battery", Some("Discharging"));
        std::fs::write(d.path().join("hidpp_battery_0/scope"), "Device\n").unwrap();
        supply(d.path(), "BAT1", "Battery", Some("Charging"));
        assert!(!on_battery_at(d.path()));
    }
}
