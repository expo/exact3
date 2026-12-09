// The OAuth and auth-session callback page: hands its URL to the window that opened it and to
// same-origin tabs, as a provider's redirect target does.
const message = { type: "exact-auth", url: location.href };
window.opener?.postMessage(message, location.origin);
const channel = new BroadcastChannel("exact-auth");
channel.postMessage(message);
channel.close();
