// The only module that talks to Rust.
//
// Every command goes through `call`, so a failure can never pass silently and
// backend error codes are translated in exactly one place. The return types
// here are the contract with `src-tauri/src/models.rs` — see types.ts.

import { translateCode } from "./i18n.js";
import type {
  AppError,
  Checkin,
  CheckinRow,
  Dashboard,
  DisciplineInput,
  DisciplineName,
  TeacherName,
  Document,
  DocumentInput,
  DocumentKind,
  EntryCheck,
  Expiry,
  ExpiringDocument,
  Filter,
  MemberDetail,
  MemberInput,
  MemberRow,
  Membership,
  PaymentMethod,
  RenewalPreview,
  Settings,
} from "./types.js";

/**
 * The bridge is read lazily, never destructured at module scope.
 *
 * `window.__TAURI__` is injected by the Tauri shell, and this module is
 * evaluated before anything renders. Destructuring it at the top meant that a
 * bridge which was missing, late, or short of one plugin threw a TypeError
 * during module evaluation — before a single component mounted — and the
 * operator got an empty window with no message. A thrown Error here at least
 * reaches the boot guard in boot.js and says what is wrong.
 */
function bridge(): NonNullable<Window["__TAURI__"]> {
  const api = window.__TAURI__;
  if (!api?.core?.invoke) {
    throw new Error(
      "Il ponte verso il backend non è disponibile (window.__TAURI__). " +
        "L'interfaccia è stata aperta fuori dall'applicazione, oppure la shell non si è avviata.",
    );
  }
  return api;
}

const invoke = <T,>(command: string, args?: Record<string, unknown>): Promise<T> =>
  bridge().core.invoke<T>(command, args);

/** Carries a message already in the operator's language. */
export class ApiError extends Error {
  readonly code: string;
  readonly params: Record<string, string>;

  constructor(payload: AppError) {
    super(translateCode(payload, "err."));
    this.name = "ApiError";
    this.code = payload.code;
    this.params = payload.params ?? {};
  }
}

type ErrorHandler = (error: ApiError) => void;
let onError: ErrorHandler = () => {};

/** Installed once, at boot, by the app shell. */
export const setErrorHandler = (fn: ErrorHandler): void => {
  onError = fn;
};

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (raw) {
    // Tauri serialises AppError as { code, message, params }. Anything else is
    // a bug in the bridge rather than a business failure, so it is wrapped with
    // a code that no catalogue maps and falls through to the raw message.
    const payload: AppError =
      raw !== null && typeof raw === "object" && "code" in raw
        ? (raw as AppError)
        : { code: "unknown", message: String(raw), params: {} };

    const error = new ApiError(payload);
    onError(error);
    throw error;
  }
}

export const api = {
  dashboard: () => call<Dashboard>("dashboard"),
  settingsAll: () => call<Settings>("settings_all"),
  settingsSet: (key: string, value: string) => call<null>("settings_set", { key, value }),
  backupNow: () => call<string>("backup_now"),

  membersList: (args: { filter?: Filter; query?: string; discipline?: string; teacher?: string; limit?: number }) =>
    call<MemberRow[]>("members_list", args),
  memberGet: (id: number) => call<MemberDetail>("member_get", { id }),
  memberCreate: (input: MemberInput, disciplines: DisciplineInput[]) =>
    call<number>("member_create", { input, disciplines }),
  memberUpdate: (id: number, input: MemberInput) => call<null>("member_update", { id, input }),
  memberArchive: (id: number) => call<null>("member_archive", { id }),
  memberEntriesAdjust: (id: number, delta: 1 | -1) =>
    call<number>("member_entries_adjust", { id, delta }),

  membershipPreview: (memberId: number) =>
    call<RenewalPreview>("membership_preview", { memberId }),
  membershipRenew: (args: {
    memberId: number;
    priceCents: number;
    paidCents: number;
    /** null when the payment-method feature is off — see src/features.ts. */
    paymentMethod: PaymentMethod | null;
    note: string;
    /** null keeps the backend's one-month end; a date is the operator's choice. */
    endsOn: string | null;
  }) => call<Membership>("membership_renew", args),
  membershipVoid: (id: number, reason: string) => call<null>("membership_void", { id, reason }),

  disciplineAdd: (memberId: number, input: DisciplineInput) =>
    call<null>("discipline_add", { memberId, input }),
  disciplineUpdate: (id: number, input: DisciplineInput) =>
    call<null>("discipline_update", { id, input }),
  disciplineRemove: (id: number) => call<null>("discipline_remove", { id }),
  disciplineNames: () => call<DisciplineName[]>("discipline_names"),
  teacherNames: () => call<TeacherName[]>("teacher_names"),
  teacherAdd: (name: string) => call<null>("teacher_add", { name }),
  teacherRemove: (id: number) => call<null>("teacher_remove", { id }),

  documentAdd: (input: DocumentInput) => call<Document>("document_add", { input }),
  documentOpen: (id: number) => call<null>("document_open", { id }),
  documentDelete: (id: number) => call<null>("document_delete", { id }),
  documentsExpiring: (kind: DocumentKind, days: number) =>
    call<ExpiringDocument[]>("documents_expiring", { kind, days }),

  expiriesList: (days: number, overdueDays: number) =>
    call<Expiry[]>("expiries_list", { days, overdueDays }),
  certificatesMissing: () => call<Expiry[]>("certificates_missing"),
  idDocumentsMissing: () => call<Expiry[]>("id_documents_missing"),

  entryCheck: (memberId: number) => call<EntryCheck>("entry_check", { memberId }),
  checkinCreate: (memberId: number, overrideReason: string | null) =>
    call<Checkin>("checkin_create", { memberId, overrideReason }),
  checkinsToday: () => call<CheckinRow[]>("checkins_today"),
};

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  notes?: string;
}

/** The update found by the last `checkForUpdate`, held so `installUpdate` can act on it. */
let pendingUpdate: TauriUpdate | null = null;

/** Ask GitHub Releases whether a newer build exists. `null` means already current. */
export async function checkForUpdate(): Promise<UpdateInfo | null> {
  const update = await bridge().updater.check();
  if (pendingUpdate && pendingUpdate !== update) await pendingUpdate.close();
  pendingUpdate = update;
  if (!update) return null;
  return { version: update.version, currentVersion: update.currentVersion, notes: update.body };
}

/** Download and install the update found by `checkForUpdate`, then restart into it. */
export async function installUpdate(): Promise<void> {
  if (!pendingUpdate) {
    throw new Error("Nessun aggiornamento in attesa: chiamare prima checkForUpdate().");
  }
  await pendingUpdate.downloadAndInstall();
  await bridge().process.relaunch();
}

/** Native file picker, restricted to what the document store accepts. */
export async function pickDocument(): Promise<string | null> {
  const dialog = bridge().dialog;
  if (!dialog?.open) {
    throw new Error("Il selettore di file non è disponibile in questa finestra.");
  }
  const chosen = await dialog.open({
    multiple: false,
    filters: [
      { name: "Documenti", extensions: ["pdf", "jpg", "jpeg", "png", "webp", "tif", "tiff"] },
    ],
  });
  // `multiple: false` means a single path, but the signature allows an array.
  return Array.isArray(chosen) ? (chosen[0] ?? null) : chosen;
}
