mod board;
mod calibration;
mod compute_fabric_jobs;
mod device_commands;
mod device_tools;
mod doctor;
mod firmware;
mod integrations;
mod jobs;
mod kindle;
mod protocol;
mod secret_file;
mod serial;
mod service_binary;
mod services;
mod tools;
mod transferdaemon;
mod validation;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // Must be the first plugin. With the deep-link feature a second launch (the OS starts a new
    // process with the wearableai:// URL as its argument) forwards the URL to the running window.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }));
    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Windows/Linux dev builds have no installer to register the scheme, so do it now.
            #[cfg(any(windows, target_os = "linux"))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                if let Err(error) = app.deep_link().register_all() {
                    log::warn!("could not register the wearableai:// scheme: {error}");
                }
            }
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
            app.manage(jobs::Jobs::default());
            app.manage(firmware::FirmwareState::default());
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
            crate::device_commands::device_reset_confirm,
            crate::device_commands::device_set_confirm_mode,
            crate::calibration::calibration_send,
            crate::calibration::calibration_reset,
            crate::calibration::calibration_analyze,
            crate::calibration::calibration_solve_six,
            crate::calibration::calibration_mount,
            crate::calibration::calibration_stride,
            crate::calibration::calibration_profiles,
            crate::calibration::calibration_profile_save,
            crate::calibration::calibration_profile_delete,
            crate::calibration::calibration_profile_export,
            crate::calibration::calibration_profile_import,
            crate::calibration::calibration_remember,
            crate::jobs::job_get,
            crate::jobs::job_list,
            crate::jobs::job_cancel,
            crate::jobs::job_answer,
            crate::tools::tools_overview,
            crate::tools::tools_install,
            crate::firmware::firmware_overview,
            crate::firmware::firmware_board_probe,
            crate::firmware::firmware_prepare_flash,
            crate::firmware::firmware_start_flash,
            crate::firmware::firmware_discard_flash,
            crate::firmware::firmware_backup,
            crate::firmware::firmware_reboot_to_application,
            crate::firmware::firmware_clear_settings,
            crate::firmware::firmware_import,
            crate::firmware::firmware_build,
            crate::validation::validation_run,
            crate::validation::validation_results,
            crate::services::services_status,
            crate::services::services_control,
            crate::service_binary::services_transferdaemon_binary,
            crate::service_binary::services_switch_binary,
            crate::kindle::kindle_status,
            crate::kindle::kindle_find_apks,
            crate::kindle::kindle_install,
            crate::kindle::kindle_build_wearables,
            crate::kindle::kindle_wireless_adb,
            crate::kindle::kindle_collect_report,
            crate::doctor::doctor_run,
            crate::doctor::doctor_fix,
            crate::compute_fabric_jobs::compute_fabric_prepare_pairing_invite,
            crate::compute_fabric_jobs::compute_fabric_prepare_pairing_accept,
            crate::compute_fabric_jobs::compute_fabric_pairing_overview,
            crate::device_tools::inspect_connected_devices,
            crate::device_tools::run_mobileagents_instrumentation,
            crate::device_tools::compile_firmware,
            crate::integrations::compute_fabric_status,
            crate::integrations::compute_fabric_operations,
            crate::compute_fabric_jobs::compute_fabric_prepare_submit,
            crate::compute_fabric_jobs::compute_fabric_prepare_cancel,
            crate::compute_fabric_jobs::compute_fabric_prepare_publish_firmware,
            crate::compute_fabric_jobs::compute_fabric_wearables,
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
            crate::serial::serial_close,
            crate::serial::serial_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
