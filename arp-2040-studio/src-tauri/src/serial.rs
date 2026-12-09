use crate::protocol::{JsonlDecoder, SerialReadBatch};
use serde::Serialize;
use serialport::{SerialPort, SerialPortType};
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::Duration;
use tauri::State;

const READ_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_READ_BYTES: usize = 4096;

#[derive(Default)]
pub struct SerialConnection {
    port: Mutex<Option<Box<dyn SerialPort>>>,
    decoder: Mutex<JsonlDecoder>,
    /// Port name and baud rate of Studio's own connection, used to reopen it after a lease.
    opened: Mutex<Option<(String, u32)>>,
    /// Set while a background job (flash, validation) has taken over the board's port.
    lease: Mutex<Option<String>>,
}

/// While alive, Studio's own connection is closed and the UI shows the port as busy.
/// Dropping it reopens Studio's connection if Studio had one.
pub struct PortLease<'a> {
    connection: &'a SerialConnection,
    reopen: Option<(String, u32)>,
}

impl PortLease<'_> {
    /// The port Studio was connected to before the lease, if any.
    pub fn previous_port(&self) -> Option<&str> {
        self.reopen.as_ref().map(|(name, _)| name.as_str())
    }
}

impl Drop for PortLease<'_> {
    fn drop(&mut self) {
        let wanted = self
            .connection
            .opened
            .lock()
            .map(|opened| opened.clone())
            .unwrap_or(None);
        if let (Some((name, baud)), Some(_)) = (self.reopen.take(), wanted) {
            // The board may still be re-enumerating after a flash or reboot.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                match open_port(&name, baud) {
                    Ok(port) => {
                        if let Ok(mut decoder) = self.connection.decoder.lock() {
                            decoder.reset();
                        }
                        if let Ok(mut current) = self.connection.port.lock() {
                            *current = Some(port);
                        }
                        break;
                    }
                    Err(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(_) => {
                        if let Ok(mut opened) = self.connection.opened.lock() {
                            *opened = None;
                        }
                        break;
                    }
                }
            }
        }
        if let Ok(mut lease) = self.connection.lease.lock() {
            *lease = None;
        }
    }
}

fn open_port(port_name: &str, baud_rate: u32) -> Result<Box<dyn SerialPort>, String> {
    serialport::new(port_name, baud_rate)
        // Native USB CDC devices may not stream until the host asserts DTR.
        .dtr_on_open(true)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(|error| describe_open_error(port_name, baud_rate, &error))
}

/// Shown when the port is taken: the usual holder is a ComputeFabric node that owns the board.
pub const HELD_BY_COMPUTEFABRIC: &str =
    "This board is held by ComputeFabric \u{2014} control it there, or release it for flashing";

fn describe_open_error(port_name: &str, baud_rate: u32, error: &serialport::Error) -> String {
    describe_open_error_text(port_name, baud_rate, &error.to_string())
}

fn describe_open_error_text(port_name: &str, baud_rate: u32, text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("busy")
    {
        format!(
            "{HELD_BY_COMPUTEFABRIC}. {port_name} is open in another program; if it is not ComputeFabric, \
             close that serial monitor or script. ({text})"
        )
    } else {
        format!("Could not open {port_name} at {baud_rate} baud: {text}")
    }
}

impl SerialConnection {
    /// Takes the port away from Studio's telemetry view for a background job.
    pub fn lease(&self, reason: &str) -> Result<PortLease<'_>, String> {
        let mut lease = self
            .lease
            .lock()
            .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
        if let Some(current) = lease.as_ref() {
            return Err(format!(
                "The board's port is already in use by Studio: {current}."
            ));
        }
        *lease = Some(reason.to_owned());
        drop(lease);
        let had_port = self
            .port
            .lock()
            .map(|mut port| port.take().is_some())
            .unwrap_or(false);
        let reopen = if had_port {
            self.opened.lock().map(|o| o.clone()).unwrap_or(None)
        } else {
            None
        };
        if had_port {
            // Give Windows a moment to release the handle before the job reopens it.
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(PortLease {
            connection: self,
            reopen,
        })
    }

    pub fn lease_reason(&self) -> Option<String> {
        self.lease.lock().ok().and_then(|lease| lease.clone())
    }

    /// Writes one newline-terminated command line to the open device port.
    pub(crate) fn write_line(&self, line: &str) -> Result<(), String> {
        if line.contains('\n') || line.len() > crate::device_commands::MAX_COMMAND_LINE {
            return Err("Refusing to send a malformed or oversized device command.".to_owned());
        }
        let mut current = self
            .port
            .lock()
            .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
        let port = current
            .as_mut()
            .ok_or_else(|| "Open the device's serial port before sending commands.".to_owned())?;
        port.write_all(line.as_bytes())
            .and_then(|()| port.write_all(b"\n"))
            .and_then(|()| port.flush())
            .map_err(|error| format!("Could not send the device command: {error}"))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortInfo {
    name: String,
    description: String,
    usb_vendor_id: Option<u16>,
    usb_product_id: Option<u16>,
}

#[tauri::command]
pub fn serial_list_ports() -> Result<Vec<SerialPortInfo>, String> {
    let ports = serialport::available_ports()
        .map_err(|error| format!("Could not enumerate serial ports: {error}"))?;

    Ok(ports
        .into_iter()
        .map(|port| {
            let (description, usb_vendor_id, usb_product_id) = match port.port_type {
                SerialPortType::UsbPort(usb) => (
                    usb.product
                        .or(usb.manufacturer)
                        .unwrap_or_else(|| "USB serial device".to_owned()),
                    Some(usb.vid),
                    Some(usb.pid),
                ),
                SerialPortType::BluetoothPort => ("Bluetooth serial device".to_owned(), None, None),
                SerialPortType::PciPort => ("PCI serial device".to_owned(), None, None),
                SerialPortType::Unknown => ("Serial device".to_owned(), None, None),
            };

            SerialPortInfo {
                name: port.port_name,
                description,
                usb_vendor_id,
                usb_product_id,
            }
        })
        .collect())
}

#[tauri::command]
pub fn serial_open(
    state: State<'_, SerialConnection>,
    port_name: String,
    baud_rate: u32,
) -> Result<(), String> {
    if port_name.trim().is_empty() {
        return Err("Select a serial port before connecting.".to_owned());
    }
    if baud_rate == 0 {
        return Err("Baud rate must be greater than zero.".to_owned());
    }

    if let Some(reason) = state.lease_reason() {
        return Err(format!("Studio is using the board's port right now ({reason}). It reconnects automatically when that finishes."));
    }
    let mut current = state
        .port
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
    if current.is_some() {
        return Err("Disconnect the current serial port before selecting another.".to_owned());
    }

    let port = open_port(&port_name, baud_rate)?;
    *state
        .opened
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())? =
        Some((port_name.clone(), baud_rate));
    state
        .decoder
        .lock()
        .map_err(|_| "Serial decoder state is unavailable.".to_owned())?
        .reset();
    *current = Some(port);
    Ok(())
}

#[tauri::command]
pub fn serial_read(state: State<'_, SerialConnection>) -> Result<SerialReadBatch, String> {
    if let Some(reason) = state.lease_reason() {
        return Ok(SerialReadBatch {
            suspended: Some(reason),
            ..SerialReadBatch::default()
        });
    }
    let mut current = state
        .port
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
    let port = current.as_mut().ok_or_else(|| {
        "No serial port is connected (Studio could not reopen it after the last board operation)."
            .to_owned()
    })?;

    let bytes_available = match port.bytes_to_read() {
        Ok(bytes_available) => bytes_available as usize,
        Err(error) => {
            let message = format!("Could not inspect serial input buffer: {error}");
            *current = None;
            drop(current);
            state
                .decoder
                .lock()
                .map_err(|_| "Serial decoder state is unavailable.".to_owned())?
                .reset();
            return Err(message);
        }
    };

    let mut buffer = [0_u8; MAX_READ_BYTES];
    let read_length = bytes_available.min(buffer.len());
    let bytes_read = if read_length == 0 {
        0
    } else {
        match port.read(&mut buffer[..read_length]) {
            Ok(bytes_read) => bytes_read,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                0
            }
            Err(error) => {
                let message = format!("Serial read failed: {error}");
                *current = None;
                drop(current);
                state
                    .decoder
                    .lock()
                    .map_err(|_| "Serial decoder state is unavailable.".to_owned())?
                    .reset();
                return Err(message);
            }
        }
    };

    let mut decoder = state
        .decoder
        .lock()
        .map_err(|_| "Serial decoder state is unavailable.".to_owned())?;
    let mut batch = decoder.push(&buffer[..bytes_read]);
    batch.bytes_read = bytes_read;
    batch.bytes_available = bytes_available;
    Ok(batch)
}

#[tauri::command]
pub fn serial_close(state: State<'_, SerialConnection>) -> Result<(), String> {
    // Also stops a running lease from reopening the port afterwards.
    *state
        .opened
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())? = None;
    let mut current = state
        .port
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
    *current = None;
    state
        .decoder
        .lock()
        .map_err(|_| "Serial decoder state is unavailable.".to_owned())?
        .reset();
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialStatus {
    connected: bool,
    port: Option<String>,
    baud_rate: Option<u32>,
    busy_reason: Option<String>,
}

#[tauri::command]
pub fn serial_status(state: State<'_, SerialConnection>) -> SerialStatus {
    let connected = state.port.lock().map(|p| p.is_some()).unwrap_or(false);
    let opened = state.opened.lock().map(|o| o.clone()).unwrap_or(None);
    SerialStatus {
        connected,
        port: opened.as_ref().map(|(name, _)| name.clone()),
        baud_rate: opened.map(|(_, baud)| baud),
        busy_reason: state.lease_reason(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_blocks_reads_and_a_second_lease() {
        let connection = SerialConnection::default();
        let lease = connection.lease("flashing firmware").unwrap();
        assert_eq!(
            connection.lease_reason().as_deref(),
            Some("flashing firmware")
        );
        assert!(connection.lease("validation").is_err());
        assert!(lease.previous_port().is_none());
        drop(lease);
        assert!(connection.lease_reason().is_none());
        assert!(connection.lease("validation").is_ok());
    }

    #[test]
    fn access_denied_says_the_board_is_held_by_computefabric() {
        let message = describe_open_error_text("COM5", 921600, "Access is denied.");
        assert!(message.starts_with(HELD_BY_COMPUTEFABRIC));
        assert!(describe_open_error_text("COM5", 921600, "No such device")
            .starts_with("Could not open COM5"));
    }
}
