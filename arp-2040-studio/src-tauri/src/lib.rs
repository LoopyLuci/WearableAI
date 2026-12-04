mod compute_fabric_jobs;
mod device_commands;
mod device_tools;
mod integrations;
mod protocol;
mod serial;
mod transferdaemon;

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
            app.manage(device_commands::DeviceCommandState::default());
            app.manage(compute_fabric_jobs::ComputeFabricConfirmations::default());
            app.manage(transferdaemon::TransferConfirmations::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crate::device_commands::device_command,
            crate::device_commands::device_pair_begin,
            crate::device_commands::device_pair_prepare,
            crate::device_commands::device_pair_confirm,
            crate::device_commands::device_pair_commit,
            crate::device_commands::device_set_stream,
            crate::device_commands::device_unpair,
            crate::device_commands::device_forget_pairing,
            crate::device_commands::device_pairings,
            crate::device_tools::inspect_connected_devices,
            crate::device_tools::run_mobileagents_instrumentation,
            crate::device_tools::compile_firmware,
            crate::integrations::compute_fabric_status,
            crate::integrations::compute_fabric_operations,
            crate::compute_fabric_jobs::compute_fabric_prepare_submit,
            crate::compute_fabric_jobs::compute_fabric_prepare_cancel,
            crate::compute_fabric_jobs::compute_fabric_confirm,
            crate::compute_fabric_jobs::compute_fabric_discard,
            crate::integrations::transferd_status,
            crate::transferdaemon::transferdaemon_overview,
            crate::transferdaemon::transferdaemon_safety_number,
            crate::transferdaemon::transferdaemon_prepare,
            crate::transferdaemon::transferdaemon_confirm,
            crate::transferdaemon::transferdaemon_discard,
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
