// @exact/purchases Web host binding (LLP 1210.005 D2/D4, P13).
// Per HostSupportTable, Target::Web is a declared refusal with no silent fallback.

export const PACKAGE_ID = "@exact/purchases";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_purchases_core"]);
export const WEB_DECLARED_REFUSAL = "Web uses web checkout rather than app-store IAP.";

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

export function createPurchasesAdapter() {
  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    async purchase() {
      refuseWeb();
    },
    destroy() {},
  });
}

export async function purchase() {
  refuseWeb();
}
