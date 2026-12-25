// The hardware comparison page's content: one entry per device in `DEVICES`.
// Facts and bullets are Ben's approved wording (queue item 1.2, boards C1 to D7).
// "Get one" opens the maker's site in the phone's browser; where Ben has an
// affiliate link it is that link, so the maker learns the visitor came from
// him. Nothing else leaves the wallet.
import bitbox02 from "../assets/hw/bitbox02.webp";
import jade from "../assets/hw/jade.webp";
import ledger from "../assets/hw/ledger.webp";
import passport from "../assets/hw/passport.webp";
import seedsigner from "../assets/hw/seedsigner.webp";
import sessionsSigner from "../assets/hw/sessions-signer.webp";
import trezor from "../assets/hw/trezor.webp";

export type Band = "$" | "$$" | "$$$" | "$ to $$$";

export interface CompareDef {
  /** The id in `DEVICES`. */
  id: string;
  photo: string;
  alt: string;
  /** A wide photo (lying flat) is given more room than a tall one. */
  wide?: boolean;
  tagline: string;
  price: string;
  band: Band;
  connects: string;
  /** Signs by QR code, never plugged in or paired. */
  airGapped: boolean;
  bluetooth: boolean;
  usb: boolean;
  /** Can be the owner's hardware key of an inheritance vault (`INHERIT_DEVICES`). */
  inheritance: boolean;
  /** The second tag on its card in the list. */
  tag: string;
  why: string[];
  worth: string[];
  /** Where "Get one" leads. None for the Sessions Signer, which is software. */
  buy?: string;
  /** Brand new and unaudited: says so on its card and its page. */
  experimental?: boolean;
}

// Every address here must match an entry under `opener:allow-open-url` in
// `src-tauri/capabilities/default.json`, or the app refuses to open it
// (0.1.111 shipped without them). `scripts/check-links.mjs` checks this. The
// list matches whole text, so a bare site needs its closing slash.
export const SEEDSIGNER_SITE = "https://seedsigner.com/";
export const SESSIONS_SIGNER_SOURCE = "https://github.com/btcsessions/session-signer";

export const COMPARE: CompareDef[] = [
  {
    id: "trezor-safe-7",
    photo: trezor,
    alt: "Trezor Safe 7",
    tagline: "Touchscreen and Bluetooth, easy day to day",
    price: "Over $200",
    band: "$$$",
    connects: "Bluetooth, USB",
    airGapped: false,
    bluetooth: true,
    usb: true,
    inheritance: false,
    tag: "Bluetooth",
    why: ["Large colour touchscreen, so it is easy to check what you sign", "Works by Bluetooth or USB, and charges wirelessly", "Open-source software, with a security chip anyone can inspect"],
    worth: ["No air gap: it always connects by Bluetooth or USB", "Connects through the Trezor Suite app", "Cannot hold an inheritance vault key yet"],
    buy: "https://affil.trezor.io/aff_c?offer_id=352&aff_id=1088",
  },
  {
    id: "bitbox02",
    photo: bitbox02,
    alt: "BitBox02",
    wide: true,
    tagline: "Small, discreet and simple",
    price: "$100 to $200",
    band: "$$",
    connects: "USB",
    airGapped: false,
    bluetooth: false,
    usb: true,
    inheritance: true,
    tag: "USB",
    why: ["Tiny and discreet: plugs straight into your phone or computer", "Open-source software and a security chip", "Backs up to a microSD card in seconds"],
    worth: ["Connects by USB only, so no air gap", "Small screen, with touch sliders that take a little practice"],
    buy: "https://bitbox.swiss/btcsessions",
  },
  {
    id: "ledger",
    photo: ledger,
    alt: "Ledger Nano Gen5",
    tagline: "The widest range, budget to premium",
    price: "$59 to $399",
    band: "$ to $$$",
    connects: "Bluetooth, USB",
    airGapped: false,
    bluetooth: true,
    usb: true,
    inheritance: true,
    tag: "Bluetooth",
    why: ["Five models, so there is one for most budgets", "Paper-like touchscreens on the newer models", "Works by Bluetooth or USB"],
    worth: ["Parts of its software are closed source", "Sells an optional online backup of your recovery phrase. It stays off unless you sign up", "No air gap"],
    buy: "https://shop.ledger.com/?r=faca",
  },
  {
    id: "jade",
    photo: jade,
    alt: "Blockstream Jade Plus, seen from the back",
    tagline: "Open source and air-gapped, at a friendly price",
    price: "$100 to $200",
    band: "$$",
    connects: "QR, Bluetooth, USB",
    airGapped: true,
    bluetooth: true,
    usb: true,
    inheritance: true,
    tag: "Air-gapped",
    why: ["Its camera signs by QR code, so it never has to plug in", "Fully open source, hardware and software", "Bitcoin only, and one of the lower prices"],
    worth: ["No security chip: unlocking with a PIN normally checks with a Blockstream server", "In an inheritance vault it connects by Bluetooth or USB, not QR", "The cheaper Jade Core has no camera"],
    buy: "https://rewards.blockstream.com/btcsessions",
  },
  {
    id: "passport-prime",
    photo: passport,
    alt: "Passport Prime",
    tagline: "A big touchscreen that never plugs in",
    price: "Over $200",
    band: "$$$",
    connects: "QR code",
    airGapped: true,
    bluetooth: false,
    usb: false,
    inheritance: false,
    tag: "Air-gapped",
    why: ["The biggest screen here: a 3.5 inch touchscreen", "Air-gapped: it signs by QR code", "Open-source hardware and software", "Also keeps 2FA codes, security keys and files"],
    worth: ["The highest price here", "Cannot hold an inheritance vault key yet"],
    buy: "https://foundation.xyz/?ref=BTCSESSIONS",
  },
  {
    id: "seedsigner",
    photo: seedsigner,
    alt: "SeedSigner in an orange case, showing its home screen",
    wide: true,
    tagline: "Build it yourself for under $50",
    price: "Under $100",
    band: "$",
    connects: "QR code",
    airGapped: true,
    bluetooth: false,
    usb: false,
    inheritance: false,
    tag: "Air-gapped",
    why: ["Parts cost under $50, and you build it yourself", "Air-gapped: QR codes only, with no Wi-Fi or Bluetooth on board", "Keeps nothing: your keys are gone when it powers off"],
    worth: ["You put it together and load the software yourself", "You load your recovery phrase every time you use it", "No security chip, and no inheritance vault key yet"],
    buy: SEEDSIGNER_SITE,
  },
  {
    id: "sessions-signer",
    photo: sessionsSigner,
    alt: "Sessions Signer in an orange case, showing its home screen",
    wide: true,
    tagline: "Our own signer, made to pair with this wallet",
    price: "Under $100",
    band: "$",
    connects: "QR code",
    airGapped: true,
    bluetooth: false,
    usb: false,
    inheritance: true,
    tag: "Air-gapped",
    why: ["Made for Sessions Wallet: pairs in one scan", "Can keep your wallet saved, opened by a code from this app", "Air-gapped, on the same low-cost parts as a SeedSigner"],
    worth: ["You build it and load the software yourself", "No security chip"],
    experimental: true,
  },
];

export type CompareFilter = "all" | "airgap" | "bluetooth" | "cheap";

export const FILTERS: { id: CompareFilter; label: string; keep: (d: CompareDef) => boolean }[] = [
  { id: "all", label: "All", keep: () => true },
  { id: "airgap", label: "Air-gapped", keep: (d) => d.airGapped },
  { id: "bluetooth", label: "Bluetooth", keep: (d) => d.bluetooth },
  { id: "cheap", label: "Under $100", keep: (d) => d.band === "$" || d.band === "$ to $$$" },
];
