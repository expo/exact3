// @exact/store-update Web host binding (LLP 1210.005 D2/D4, P13).
// Per HostSupportTable, Target::Web is a declared refusal with no silent fallback.

export const PACKAGE_ID = "@exact/store-update";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_store_update_core"]);
export const WEB_DECLARED_REFUSAL = "Web applications reload directly from the origin.";

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function refuseWeb() {
  throw new ExactModuleError("DECLARED_REFUSAL", WEB_DECLARED_REFUSAL);
}

export function createStoreUpdateAdapter() {
  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    async environment() {
      refuseWeb();
    },
    async checkUpdate() {
      refuseWeb();
    },
    async startUpdate() {
      refuseWeb();
    },
    destroy() {},
  });
}

export async function environment() {
  refuseWeb();
}

export async function checkUpdate() {
  refuseWeb();
}

export async function startUpdate() {
  refuseWeb();
}
