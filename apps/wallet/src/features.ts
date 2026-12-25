/**
 * New passkey backups. On since 0.1.100. Since 0.1.110 passkeys are made
 * for the permanent address (`PASSKEY_RP_ID` = id.sessionswallet.com); a
 * passkey made before that, for btcsessions.github.io, no longer restores
 * and is renewed from Backup & devices (`components/RenewPasskey.tsx`).
 */
export const PASSKEY_BACKUPS = true;
