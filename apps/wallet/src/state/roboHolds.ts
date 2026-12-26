import { create } from "zustand";
import type { RoboHold } from "../api/types";

/**
 * Payments RoboSats only holds, so the history can say "Held" and "Returned".
 * In a file of its own, importing nothing from the wallet's other state: the
 * history's rows are loaded while that state is still being set up.
 */
export const useRoboHolds = create<{ holds: RoboHold[] }>(() => ({ holds: [] }));
