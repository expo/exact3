// Web brownfield `<exact-app>` custom element hosting an isolated Shadow Root
// (`LLP 1172.017` E1/E2/E6/E8/E9/E10, `LLP 1209.010` D1).
//
// Zero process- or window-wide mutable state (`P12`): every mount instance
// holds its own shadow root, injected grants/services, history ownership mode,
// and teardown lifecycle.

export const ALLOWED_HISTORY_OWNERS = Object.freeze(['host', 'exact']);

/**
 * Create one isolated brownfield Exact mount inside `hostElement`.
 *
 * Enforces:
 * - Shadow DOM isolation (`LLP 1172.017` E1/E2/E9): refuses light DOM mounts.
 * - Single history owner (`LLP 1172.017` E6): `'host'` or `'exact'`, never both.
 * - Explicit host-injected grants & services (`LLP 1172.017` E8).
 * - Clean teardown leaving zero host state or DOM residue (`LLP 1172.017` E10).
 */
export function createExactAppMount(hostElement, options = {}) {
  if (!hostElement || typeof hostElement.attachShadow !== 'function') {
    throw new Error('exact-app.invalid-host: host element must support attachShadow');
  }
  if (options.lightDom === true || options.shadow === false) {
    throw new Error(
      'exact-app.light-dom-refused: brownfield <exact-app> requires a Shadow Root (LLP 1172.017 E1/E9); light DOM is standalone-only',
    );
  }
  const shadowMode = options.shadowMode ?? 'open';
  if (shadowMode !== 'open' && shadowMode !== 'closed') {
    throw new Error(`exact-app.invalid-shadow-mode: expected open or closed, got ${shadowMode}`);
  }
  const historyOwner = options.historyOwner ?? 'host';
  if (!ALLOWED_HISTORY_OWNERS.includes(historyOwner)) {
    throw new Error(
      `exact-app.invalid-history-owner: expected one of ${ALLOWED_HISTORY_OWNERS.join(', ')}, got ${String(historyOwner)}`,
    );
  }
  if (options.hostOwnsHistory && options.exactOwnsHistory) {
    throw new Error(
      'exact-app.dual-history-owner: exactly one side may own browser history (LLP 1172.017 E6)',
    );
  }

  const shadowRoot = hostElement.shadowRoot ?? hostElement.attachShadow({ mode: shadowMode });
  const grants = Object.freeze({ ...(options.grants ?? {}) });
  const services = Object.freeze({ ...(options.services ?? {}) });
  const appId = String(options.appId ?? 'exact-app');
  let mounted = true;
  let route = String(options.initialRoute ?? '/');
  const teardownHooks = [];

  if (typeof shadowRoot.setContent === 'function') {
    shadowRoot.setContent(`<div data-exact-app="${appId}" data-route="${route}"></div>`);
  } else if ('innerHTML' in shadowRoot) {
    shadowRoot.innerHTML = `<div data-exact-app="${appId}" data-route="${route}"></div>`;
  }

  return Object.freeze({
    appId,
    shadowMode,
    historyOwner,
    grants,
    services,
    get mounted() {
      return mounted;
    },
    get route() {
      return route;
    },
    get shadowRoot() {
      return shadowMode === 'open' ? shadowRoot : null;
    },
    hasShadowRoot() {
      return shadowRoot != null;
    },
    navigate(nextRoute) {
      if (!mounted) {
        throw new Error('exact-app.disposed: cannot navigate after unmount');
      }
      route = String(nextRoute);
      if (historyOwner === 'host' && typeof options.onHostNavigate === 'function') {
        options.onHostNavigate(route);
      }
      if (typeof shadowRoot.setContent === 'function') {
        shadowRoot.setContent(`<div data-exact-app="${appId}" data-route="${route}"></div>`);
      } else if ('innerHTML' in shadowRoot) {
        shadowRoot.innerHTML = `<div data-exact-app="${appId}" data-route="${route}"></div>`;
      }
      return route;
    },
    onTeardown(fn) {
      if (typeof fn === 'function') {
        teardownHooks.push(fn);
      }
    },
    unmount() {
      if (!mounted) return;
      mounted = false;
      while (teardownHooks.length > 0) {
        const fn = teardownHooks.pop();
        fn();
      }
      if (typeof shadowRoot.setContent === 'function') {
        shadowRoot.setContent('');
      } else if ('innerHTML' in shadowRoot) {
        shadowRoot.innerHTML = '';
      }
    },
  });
}

/**
 * Define the `<exact-app>` custom element class on a supplied `customElements`
 * registry (no implicit global registry mutation when testing in isolation).
 */
export function defineExactAppElement(registry, BaseElement, tagName = 'exact-app') {
  class ExactAppElement extends BaseElement {
    constructor() {
      super();
      this._exactMount = null;
      this._exactOptions = {};
    }

    configure(options) {
      this._exactOptions = { ...(options ?? {}) };
      return this;
    }

    connectedCallback() {
      if (!this._exactMount) {
        this._exactMount = createExactAppMount(this, this._exactOptions);
      }
    }

    disconnectedCallback() {
      if (this._exactMount) {
        this._exactMount.unmount();
        this._exactMount = null;
      }
    }

    get session() {
      return this._exactMount;
    }
  }

  if (registry && typeof registry.define === 'function') {
    if (!registry.get || !registry.get(tagName)) {
      registry.define(tagName, ExactAppElement);
    }
  }
  return ExactAppElement;
}
