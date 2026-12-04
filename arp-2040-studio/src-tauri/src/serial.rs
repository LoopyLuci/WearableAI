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
}

impl SerialConnection {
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

    let mut current = state
        .port
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
    if current.is_some() {
        return Err("Disconnect the current serial port before selecting another.".to_owned());
    }

    let port = serialport::new(&port_name, baud_rate)
        // Native USB CDC devices may not stream until the host asserts DTR.
        .dtr_on_open(true)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(|error| format!("Could not open {port_name} at {baud_rate} baud: {error}"))?;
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
    let mut current = state
        .port
        .lock()
        .map_err(|_| "Serial connection state is unavailable.".to_owned())?;
    let port = current
        .as_mut()
        .ok_or_else(|| "No serial port is connected.".to_owned())?;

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
