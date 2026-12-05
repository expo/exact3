import { describe, expect, test } from 'bun:test';
import { createExactAppMount, defineExactAppElement } from './exact-app-element.mjs';

function makeFakeHostElement() {
  let shadow = null;
  return {
    get shadowRoot() {
      return shadow && shadow.mode === 'open' ? shadow : null;
    },
    attachShadow({ mode }) {
      shadow = { mode, innerHTML: '' };
      return shadow;
    },
    _peekShadow() {
      return shadow;
    },
  };
}

describe('LLP 1209.010 D1 <exact-app> brownfield shadow-root mount', () => {
  test('mounts in a Shadow Root with host grants, cooperative history, and clean removal', () => {
    const navigated = [];
    let cleaned = false;
    const host = makeFakeHostElement();
    const mount = createExactAppMount(host, {
      appId: 'shop-embed',
      historyOwner: 'host',
      initialRoute: '/cart',
      grants: { network: ['https://api.example.test'] },
      services: { authToken: () => 'tok_123' },
      onHostNavigate: (r) => navigated.push(r),
    });
    mount.onTeardown(() => {
      cleaned = true;
    });

    expect(mount.hasShadowRoot()).toBe(true);
    expect(mount.shadowRoot.innerHTML).toContain('data-exact-app="shop-embed"');
    expect(mount.grants.network).toEqual(['https://api.example.test']);
    expect(mount.services.authToken()).toBe('tok_123');

    mount.navigate('/checkout');
    expect(navigated).toEqual(['/checkout']);
    expect(mount.route).toBe('/checkout');

    // Clean removal (LLP 1172.017 E10): clears shadow root & runs teardown hooks.
    mount.unmount();
    expect(cleaned).toBe(true);
    expect(mount.mounted).toBe(false);
    expect(host._peekShadow().innerHTML).toBe('');
    expect(() => mount.navigate('/after-unmount')).toThrow(/exact-app\.disposed/);
  });

  test('seeded: refuses light DOM brownfield embed and dual history ownership', () => {
    const host = makeFakeHostElement();
    expect(() => createExactAppMount(host, { lightDom: true })).toThrow(
      /exact-app\.light-dom-refused/,
    );
    expect(() =>
      createExactAppMount(host, { hostOwnsHistory: true, exactOwnsHistory: true }),
    ).toThrow(/exact-app\.dual-history-owner/);
  });

  test('P12: two concurrent <exact-app> custom elements isolate state completely', () => {
    const defined = new Map();
    const registry = {
      get: (k) => defined.get(k),
      define: (k, cls) => defined.set(k, cls),
    };
    class FakeElement {
      constructor() {
        this._shadow = null;
      }
      get shadowRoot() {
        return this._shadow;
      }
      attachShadow({ mode }) {
        this._shadow = { mode, innerHTML: '' };
        return this._shadow;
      }
    }
    const ExactApp = defineExactAppElement(registry, FakeElement);
    expect(registry.get('exact-app')).toBe(ExactApp);

    const a = new ExactApp().configure({ appId: 'app-a', initialRoute: '/a' });
    const b = new ExactApp().configure({ appId: 'app-b', initialRoute: '/b' });
    a.connectedCallback();
    b.connectedCallback();

    a.session.navigate('/a/2');
    expect(a.session.route).toBe('/a/2');
    expect(b.session.route).toBe('/b');

    a.disconnectedCallback();
    expect(a.session).toBe(null);
    expect(b.session.mounted).toBe(true);
    b.disconnectedCallback();
    expect(b.session).toBe(null);
  });
});
