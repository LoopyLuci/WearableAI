mod device_tools;
mod integrations;
mod protocol;
mod serial;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            app.manage(serial::SerialConnection::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crate::device_tools::inspect_connected_devices,
            crate::device_tools::run_mobileagents_instrumentation,
            crate::device_tools::compile_firmware,
            crate::integrations::compute_fabric_status,
            crate::integrations::compute_fabric_operations,
            crate::integrations::transferd_status,
            crate::integrations::model_mistress_models,
            crate::integrations::model_mistress_load,
            crate::integrations::model_mistress_unload,
            crate::integrations::model_mistress_infer,
            crate::integrations::model_mistress_protocol_status,
            crate::integrations::model_mistress_protocol_check,
            crate::serial::serial_list_ports,
            crate::serial::serial_open,
            crate::serial::serial_read,
            crate::serial::serial_close
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
