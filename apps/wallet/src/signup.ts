import { useWallet } from "./state/store";

/**
 * Where a Buy/Sell tile sends someone who has no account there yet: Ben's
 * referral links. Each must be on the app's list of addresses it may open
 * (`opener:allow-open-url` in `capabilities/default.json`), or the tap does
 * nothing on a phone; `npm test` checks that.
 */
export const SIGNUP = {
  bitcoinWell: "https://bitcoinwell.com/app/signup?referral=btcsessions",
  hodlHodl: "https://hodlhodl.com/join/BTCSESSION",
};

/** Open a sign-up page in the browser. If it can't, say so and name the site. */
export async function openSignup(url: string) {
  try {
    if ("__TAURI_INTERNALS__" in window) {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
    } else {
      window.open(url, "_blank", "noopener");
    }
  } catch {
    useWallet.getState().notify("error", `Couldn't open your browser. Go to ${new URL(url).hostname.replace(/^www\./, "")} to sign up.`);
  }
}
