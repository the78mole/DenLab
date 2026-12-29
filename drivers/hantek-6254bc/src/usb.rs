//! Finds the oscilloscope on the USB.

use denlab_core::driver::Failure;
use denlab_core::setup::Connection;
use hantek6xx4_lib::transport::{PID, VID};
use hantek6xx4_lib::DeviceInfo;

/// The oscilloscope that the setup means. Without a connection in the setup,
/// there must be only one.
pub fn find(connection: Option<&Connection>) -> Result<DeviceInfo, Failure> {
    let wanted = match connection {
        None => None,
        Some(Connection::UsbSlot(slot)) => Some(slot.trim()),
        Some(_) => {
            let reason = "this driver finds the instrument by usb_slot, or without connection";
            return Err(Failure::Refused(reason.into()));
        }
    };
    let devices = rusb::devices().map_err(|e| Failure::Lost(e.to_string()))?;
    let mut found = Vec::new();
    for device in devices.iter() {
        let Ok(descriptor) = device.device_descriptor() else {
            continue;
        };
        if (descriptor.vendor_id(), descriptor.product_id()) != (VID, PID) {
            continue;
        }
        let ports = device.port_numbers().unwrap_or_default();
        let info = DeviceInfo {
            bus: device.bus_number(),
            address: device.address(),
            vendor_id: VID,
            product_id: PID,
        };
        found.push((slot(info.bus, &ports), info));
    }
    choose(wanted, found).map_err(Failure::Lost)
}

/// Name of a USB slot as Linux writes it, such as "1-4.2".
fn slot(bus: u8, ports: &[u8]) -> String {
    let ports: Vec<_> = ports.iter().map(u8::to_string).collect();
    format!("{bus}-{}", ports.join("."))
}

fn choose<T>(wanted: Option<&str>, mut found: Vec<(String, T)>) -> Result<T, String> {
    let slots: Vec<_> = found.iter().map(|(slot, _)| slot.clone()).collect();
    let slots = slots.join(", ");
    if found.is_empty() {
        return Err("no Hantek 6254BC is connected".into());
    }
    let index = match wanted {
        Some(wanted) => found.iter().position(|(slot, _)| slot == wanted),
        None if found.len() == 1 => Some(0),
        None => {
            return Err(format!(
                "several oscilloscopes are connected, state usb_slot in the setup: {slots}"
            ))
        }
    };
    match (index, wanted) {
        (Some(index), _) => Ok(found.swap_remove(index).1),
        (None, wanted) => Err(format!(
            "no Hantek 6254BC in the USB slot {}, only in {slots}",
            wanted.unwrap_or_default()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_is_written_as_in_linux() {
        assert_eq!(slot(1, &[4, 2]), "1-4.2");
    }

    #[test]
    fn instrument_is_never_guessed() {
        let one = || vec![("1-4".to_string(), 'a')];
        let two = || vec![("1-4".to_string(), 'a'), ("3-1.2".to_string(), 'b')];
        assert_eq!(choose(None, one()), Ok('a'));
        assert_eq!(choose(Some("3-1.2"), two()), Ok('b'));
        assert!(choose(None, two()).unwrap_err().contains("1-4, 3-1.2"));
        assert!(choose(Some("1-5"), one()).unwrap_err().contains("1-5"));
        assert!(choose::<char>(None, vec![]).is_err());
    }

    #[test]
    fn port_is_refused() {
        let port = Connection::Port("/dev/ttyUSB0".into());
        assert!(matches!(find(Some(&port)), Err(Failure::Refused(_))));
    }
}
