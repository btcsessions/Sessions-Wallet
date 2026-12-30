mod alerts;
mod backup;
mod backup_check;
mod biometric;
mod bitbox;
mod bitcoinwell;
mod btcmap;
mod commands;
mod config;
mod jade;
mod ledger;
mod link;
mod private;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod scrub;
#[cfg(target_os = "android")]
mod logcat;
mod monitor;
mod multisig_hw;
#[cfg(desktop)]
mod desktop;
mod freedomia;
mod hodlhodl;
mod robosats;
mod group;
mod group_join;
mod group_spend;
mod hidden;
mod inherit;
mod node;
mod nostr_id;
mod nwc;
mod passkey;
mod paylabels;
mod pos;
mod liquid;
mod silent;
mod spend;
mod state;
mod tor;
mod vault;

use std::sync::Arc;

use tauri::{Emitter, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "android")]
    logcat::init();
    tauri::Builder::default()
        // Trezor Suite on phones: we open its deep link, it calls us back.
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        // BitBox02 over USB on Android (USB permission + HID reports).
        .plugin(tauri_plugin_bitbox::init())
        // Blockstream Jade over Bluetooth LE on Android (scan, bond, GATT).
        .plugin(tauri_plugin_jade::init())
        // Passkeys with PRF (Android Credential Manager), for passkey wallets.
        .plugin(tauri_plugin_passkey::init())
        // Fingerprint / face unlock (Android Keystore + BiometricPrompt).
        .plugin(tauri_plugin_biometric_vault::init())
        // Payment notifications, and watching with the app closed.
        .plugin(tauri_plugin_alerts::init())
        // Save or share wallet export files.
        .plugin(tauri_plugin_files::init())
        .plugin(tauri_plugin_marmot::init())
        // Freedomia's own sign-in page in a view of its own (Android).
        .plugin(tauri_plugin_siteview::init())
        // The QR scanner uses the camera from inside the webview.
        .on_permission_request(|_, kind| match kind {
            tauri::webview::PermissionKind::Camera => tauri::webview::PermissionResponse::Allow,
            _ => tauri::webview::PermissionResponse::Default,
        })
        .on_window_event(|_window, _event| {
            #[cfg(desktop)]
            desktop::on_window_event(_window, _event);
        })
        .setup(|app| {
            #[cfg(desktop)]
            desktop::setup(app)?;
            #[cfg(target_os = "linux")]
            if let Some(w) = app.get_webview_window("main") {
                // WebKitGTK ships with getUserMedia switched off.
                let _ = w.with_webview(|wv| {
                    use webkit2gtk::{SettingsExt, WebViewExt};
                    if let Some(s) = wv.inner().settings() {
                        s.set_enable_media_stream(true);
                    }
                });
            }
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            // Tell the UI when an account changes so it refreshes at once:
            // `wallet://changed` with `{ account }`, and the older
            // payload-less `wallet-changed`.
            // Then look for newly arrived payments (`wallet://payment`, and a
            // notification when the app isn't on screen).
            let emitter = app.handle().clone();
            let notify: state::Notify = Arc::new(move |account: &sessions_core::AccountId| {
                let _ = emitter.emit(
                    "wallet://changed",
                    serde_json::json!({ "account": account.0 }),
                );
                let _ = emitter.emit("wallet-changed", ());
                alerts::Alerts::changed(&emitter, account.clone());
            });
            app.manage(tor::new(app.handle(), &dir));
            app.manage(bitbox::BitBoxState::new(&dir));
            app.manage(jade::JadeState::new());
            app.manage(ledger::LedgerState::new());
            let state = state::AppState::new(dir, Some(notify));
            // Bind the wallet vault to this phone's Keystore.
            #[cfg(target_os = "android")]
            state.set_device_key(Arc::new(KeystoreKey(app.handle().clone())));
            // `backup://status` (BackupStatus) whenever it changes, and
            // `backup://restored` (RestoreResult) when the backup loop
            // restored a wallet's state on its own.
            let emitter = app.handle().clone();
            state
                .backup
                .set_emitter(Arc::new(move |event: &str, payload| {
                    let _ = emitter.emit(event, payload);
                }));
            let emitter = app.handle().clone();
            state
                .alerts
                .set_emitter(Arc::new(move |event: &str, payload| {
                    let _ = emitter.emit(event, payload);
                }));
            // Nostr Wallet Connect budget use goes back into the config.
            let handle = app.handle().clone();
            let _ = state
                .nwc_saver
                .set(Arc::new(move |c: &sessions_nwc::Connection| {
                    let (handle, c) = (handle.clone(), c.clone());
                    tauri::async_runtime::spawn(async move {
                        let state = handle.state::<state::AppState>();
                        nwc::save_usage(&state, &c).await;
                    });
                }));
            app.manage(state);

            // Group vaults: take up invites, move setups along, raise badges.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(group::run(handle));

            // Keep the encrypted state backup up to date.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<state::AppState>();
                backup::run(&state).await;
            });

            // Keep swaps moving in the background: Boltz hold invoices only
            // settle after we claim, so this can't wait for a manual refresh.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut round: u64 = 0;
                loop {
                    // While a swap is in flight it is ticked every 3
                    // seconds (so its claim goes out, and shows, quickly);
                    // everything else here keeps its 10-second round.
                    let mut waited = 0;
                    while waited < 10 {
                        let state = handle.state::<state::AppState>();
                        let wallet = state.inner.lock().await.as_ref().map(|u| u.wallet.clone());
                        let busy = match &wallet {
                            Some(w) => w.swaps_busy().await,
                            None => false,
                        };
                        let nap = if busy { 3 } else { 10 - waited };
                        tokio::time::sleep(std::time::Duration::from_secs(nap)).await;
                        waited += nap;
                        if busy && waited < 10 {
                            if let Some(w) = wallet {
                                w.tick_swaps().await;
                            }
                        }
                    }
                    round += 1;
                    let state = handle.state::<state::AppState>();
                    let (wallet, liquid) = match state.inner.lock().await.as_ref() {
                        Some(u) => (Some(u.wallet.clone()), u.liquid.clone()),
                        None => (None, None),
                    };
                    if let Some(w) = wallet {
                        w.tick_swaps().await;
                    }
                    // The Liquid account's small questions about what it is
                    // waiting for (an address shown, a payment unconfirmed).
                    if let Some(l) = liquid {
                        if let Err(e) = l.watch_tick().await {
                            tracing::debug!("liquid: {e}");
                        }
                    }
                    // Private receives waiting at the mint: move them on.
                    private::tick(&handle).await;
                    // Incoming payjoins: every 30 s, for accounts that opted in.
                    if round.is_multiple_of(3) {
                        for account in state.payjoin_receivers().await {
                            if let Err(e) = account.payjoin_tick().await {
                                tracing::warn!("payjoin: {e}");
                            }
                        }
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            tor::tor_status,
            tor::tor_check,
            group::group_tor_restart,
            spend::spend_state,
            spend::bitrefill_sign_in,
            spend::bitrefill_finish_sign_in,
            spend::bitrefill_sign_out,
            spend::bitrefill_search,
            spend::bitrefill_product,
            spend::bitrefill_buy,
            spend::bitrefill_check,
            spend::bitrefill_dismiss,
            spend::bitrefill_orders,
            spend::bitrefill_import_order,
            spend::bitrefill_sync,
            spend::cards,
            spend::card_save,
            spend::card_archive,
            spend::card_delete,
            spend::card_set_barcode,
            spend::card_read_barcode,
            spend::card_open_link,
            spend::spend_diagnostics,
            btcmap::btcmap_status,
            btcmap::btcmap_sync,
            btcmap::btcmap_near,
            btcmap::btcmap_place,
            btcmap::btcmap_open,
            btcmap::btcmap_forget,
            freedomia::freedomia_state,
            freedomia::freedomia_open,
            freedomia::freedomia_refresh,
            freedomia::freedomia_sign_out,
            bitcoinwell::bitcoinwell_state,
            bitcoinwell::bitcoinwell_save,
            bitcoinwell::bitcoinwell_forget,
            bitcoinwell::bitcoinwell_buys_to,
            bitcoinwell::bitcoinwell_buys_address,
            bitcoinwell::bitcoinwell_payee_add,
            bitcoinwell::bitcoinwell_payee_edit,
            bitcoinwell::bitcoinwell_payee_remove,
            bitcoinwell::bitcoinwell_address_replace,
            bitcoinwell::bitcoinwell_address_accept,
            bitcoinwell::bitcoinwell_address_keep,
            bitcoinwell::bitcoinwell_sell_forget,
            bitcoinwell::bitcoinwell_pay_target,
            bitcoinwell::bitcoinwell_paid,
            bitcoinwell::bitcoinwell_history,
            bitcoinwell::bitcoinwell_note_price,
            bitcoinwell::bitcoinwell_apps,
            bitcoinwell::bitcoinwell_bank_app,
            bitcoinwell::bitcoinwell_open_bank,
            bitcoinwell::bitcoinwell_open_site,
            robosats::robosats_state,
            robosats::robosats_resume,
            robosats::robosats_connect,
            robosats::robosats_tor,
            robosats::robosats_leave,
            robosats::robosats_offers,
            robosats::robosats_take,
            robosats::robosats_quote,
            robosats::robosats_make,
            robosats::robosats_trade,
            robosats::robosats_act,
            robosats::robosats_statement,
            robosats::robosats_payout,
            robosats::robosats_handed,
            robosats::robosats_holds,
            robosats::robosats_chat,
            robosats::robosats_chat_send,
            robosats::robosats_alert,
            robosats::robosats_robot_code,
            robosats::robosats_forget,
            hodlhodl::hodlhodl_state,
            hodlhodl::hodlhodl_connect,
            hodlhodl::hodlhodl_disconnect,
            hodlhodl::hodlhodl_set_prefs,
            hodlhodl::hodlhodl_offers,
            hodlhodl::hodlhodl_offer,
            hodlhodl::hodlhodl_start,
            hodlhodl::hodlhodl_trade,
            hodlhodl::hodlhodl_trades,
            hodlhodl::hodlhodl_paid,
            hodlhodl::hodlhodl_cancel,
            hodlhodl::hodlhodl_chat,
            hodlhodl::hodlhodl_my_instructions,
            hodlhodl::hodlhodl_sell_start,
            hodlhodl::hodlhodl_lock,
            hodlhodl::hodlhodl_payout,
            hodlhodl::hodlhodl_sign_payout,
            hodlhodl::hodlhodl_open,
            commands::status,
            commands::private_open,
            commands::private_close,
            commands::private_view,
            commands::private_confirm,
            commands::private_activity,
            commands::private_save_modules,
            commands::make_account_private,
            commands::make_account_public,
            commands::create_wallet,
            commands::restore_wallet,
            commands::unlock,
            commands::lock,
            commands::reveal_phrase,
            commands::signer_unlock_code,
            commands::accounts,
            commands::add_account,
            commands::rename_account,
            jade::jade_qr_pin,
            commands::discover_hot_accounts,
            commands::scan_descriptors,
            commands::cosigner_key,
            commands::sync,
            commands::activity,
            commands::parse,
            commands::plan_payment,
            commands::plan_move,
            commands::prepare,
            commands::confirm,
            commands::resume,
            commands::receive,
            commands::redeem,
            commands::create_token,
            commands::layout,
            commands::save_layout,
            commands::fee_rates,
            commands::btc_price,
            commands::btc_price_at,
            commands::settings,
            commands::save_settings,
            commands::unavailable_accounts,
            commands::lightning_address,
            commands::lightning_address_available,
            commands::register_lightning_address,
            commands::spending_deposits,
            commands::claim_deposit,
            commands::spending_health,
            commands::prepare_spending_recovery,
            commands::recover_spending,
            commands::refund_deposit,
            commands::remove_account,
            commands::connect_info,
            commands::connect_check,
            commands::connect_hardware,
            commands::claim_ecash_quote,
            commands::check_ecash_mint,
            commands::ecash_contact,
            commands::ecash_mints,
            commands::ecash_add_mint,
            commands::ecash_remove_mint,
            commands::ecash_move_to_main,
            commands::payjoin_receive,
            commands::set_payjoin_receive,
            commands::inspect_descriptor,
            commands::account_details,
            commands::receive_quote,
            commands::trezor_sign_request,
            commands::trezor_merge,
            bitbox::bitbox_descriptors,
            bitbox::bitbox_sign,
            bitbox::bitbox_show_address,
            jade::jade_descriptors,
            jade::jade_sign,
            jade::jade_show_address,
            ledger::ledger_cancel,
            ledger::ledger_descriptors,
            ledger::ledger_sign,
            ledger::ledger_show_address,
            ledger::ledger_multisig_key,
            ledger::ledger_register_multisig,
            ledger::ledger_show_multisig_address,
            commands::tx_details,
            commands::sync_account,
            commands::check_incoming,
            commands::watch_address,
            commands::prepare_bump,
            commands::confirm_quote,
            commands::list_utxos,
            commands::set_label,
            commands::label_next,
            commands::payment_txid,
            commands::set_frozen,
            commands::backup_status,
            commands::backup_now,
            commands::set_phrase_backed_up,
            commands::restore_state,
            backup_check::test_backup,
            commands::prefs,
            commands::save_prefs,
            passkey::passkey_supported,
            passkey::create_passkey_wallet,
            passkey::restore_with_passkey,
            passkey::enable_passkey_backup,
            passkey::renew_passkey_backup,
            passkey::disable_passkey_backup,
            biometric::biometric_status,
            biometric::enable_biometric,
            biometric::disable_biometric,
            biometric::unlock_biometric,
            bitbox::bitbox_cancel,
            bitbox::bitbox_multisig_key,
            bitbox::bitbox_register_multisig,
            bitbox::bitbox_show_multisig_address,
            jade::jade_cancel,
            jade::jade_multisig_key,
            jade::jade_register_multisig,
            jade::jade_show_multisig_address,
            multisig_hw::trezor_multisig_sign_request,
            multisig_hw::trezor_multisig_merge,
            multisig_hw::trezor_multisig_address_request,
            vault::file_export,
            vault::vault_phone_key,
            vault::vault_read_key,
            vault::vault_create,
            vault::vault_import_preview,
            vault::vault_import,
            vault::vault_details,
            vault::vault_set_key_label,
            vault::vault_export,
            vault::vault_signatures,
            vault::vault_combine,
            vault::proposals,
            vault::proposal_save,
            vault::proposal_delete,
            group::group_create,
            group::group_view,
            group::group_code,
            group::group_requests,
            group::group_approve,
            group::group_ignore,
            group::group_list,
            group::group_accounts,
            group::group_delete,
            multisig_hw::hardware_address_index,
            multisig_hw::trezor_address_request,
            commands::set_secure_screen,
            commands::sync_status,
            commands::remove_linked_device,
            commands::sync_now,
            node::test_connection,
            node::node_log,
            node::nodes,
            node::save_node,
            node::use_node,
            node::public_servers,
            node::forget_node,
            pos::pos_settings,
            pos::save_pos_settings,
            silent::silent_view,
            silent::silent_set,
            silent::silent_rescan,
            liquid::liquid_view,
            liquid::liquid_add,
            liquid::liquid_set_swaps,
            liquid::liquid_swap_estimate,
            liquid::liquid_refresh,
            node::chain_status,
            node::allow_local_network,
            private::private_pay_prepare,
            private::private_pay,
            private::private_receive,
            private::private_receive_quote,
            link::link_offer,
            link::link_poll,
            link::link_finish,
            link::link_cancel,
            link::link_scan,
            link::link_send,
            group::group_respond,
            group::group_set_name,
            group::group_propose,
            group::group_submit_key,
            group::group_finalize,
            group::group_confirm,
            group_join::group_join_lookup,
            group_join::group_join_send,
            group::group_diagnostics,
            group::group_leave,
            group::group_send_phone_key,
            group::group_summary,
            inherit::inherit_view,
            inherit::inherit_roles,
            inherit::inherit_reset,
            inherit::inherit_claim_prepare,
            inherit::inherit_claim_send,
            inherit::inherit_report_check,
            inherit::inherit_set_heads_up,
            inherit::inherit_device_shown,
            inherit::inherit_seen,
            group_spend::group_spends,
            group_spend::group_spend_propose,
            group_spend::group_spend_sign,
            group_spend::group_spend_sign_phone,
            group_spend::group_spend_decline,
            group_spend::group_spend_cancel,
            group_spend::group_spend_sent,
            group_spend::group_chat,
            group_spend::group_chat_send,
            group_spend::group_chat_read,
            nostr_id::nostr_identity,
            nostr_id::nostr_update,
            nwc::nwc_list,
            nwc::nwc_create,
            nwc::nwc_update,
            nwc::nwc_delete,
            nwc::nwc_uri,
            commands::diagnostic_log,
            commands::alerts_status,
            commands::device_utc_offset,
            commands::alerts_request_notifications,
            commands::alerts_request_unrestricted,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Sessions Wallet")
        .run(|_app, _event| {
            #[cfg(desktop)]
            desktop::on_run_event(_app, &_event);
        });
}

/// The Android Keystore device key (through the biometric-vault plugin).
#[cfg(target_os = "android")]
struct KeystoreKey(tauri::AppHandle);

#[cfg(target_os = "android")]
#[async_trait::async_trait]
impl state::DeviceKey for KeystoreKey {
    async fn wrap(&self, secret: &[u8]) -> sessions_core::Result<Vec<u8>> {
        let v = self.0.state::<tauri_plugin_biometric_vault::BiometricVault<tauri::Wry>>();
        v.device_wrap(secret)
            .await
            .map_err(|e| sessions_core::Error::Crypto(e.to_string()))
    }

    async fn unwrap(&self, wrapped: &[u8]) -> sessions_core::Result<Vec<u8>> {
        let v = self.0.state::<tauri_plugin_biometric_vault::BiometricVault<tauri::Wry>>();
        v.device_unwrap(wrapped)
            .await
            .map(|z| z.to_vec())
            .map_err(|e| sessions_core::Error::Crypto(e.to_string()))
    }
}
