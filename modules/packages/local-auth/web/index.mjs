// @exact/local-auth Web host binding (LLP 1210.005 D2/D4, P13).
// Per HostSupportTable, Target::Web is a declared refusal with no silent fallback.

export const PACKAGE_ID = "@exact/local-auth";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_local_auth_core"]);
export const WEB_DECLARED_REFUSAL = "Use @exact/passkeys for browser user verification.";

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

export function createLocalAuthAdapter() {
  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    async canAuthenticate() {
      refuseWeb();
    },
    async authenticate() {
      refuseWeb();
    },
    destroy() {},
  });
}

export async function canAuthenticate() {
  refuseWeb();
}

export async function authenticate() {
  refuseWeb();
}
