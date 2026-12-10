// `navigator` + `sendBeacon` (analytics fire-and-forget POST); its `clipboard` is clipboard.js's.

import { Event, EventTarget, installEventHandlerAttrs } from './events.js';
import { fireEvent } from './dispatch.js';
import { serviceWorkerContainer } from './sw-client.js';
import { clipboard } from './clipboard.js';
import { beacon } from './fetch.js';
import { credentials } from './webauthn.js';
import { lockManager } from './locks.js';
import { geolocation, permissions } from './geolocation.js';
import {
  defineMediaCapabilities, defineMediaDevices, defineMimeType, defineMimeTypeArray, defineNavigator, defineNetworkInformation,
  definePlugin, definePluginArray, defineUserActivation
} from './generated/bindings.js';
import {
  PLATFORM,
  interfaceCheck,
  ownRealm,
  rejectedPromise,
  resolvedPromise,
  slotsOf,
  thisIs, exposeInterface
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import { apiBaseURL } from './platform-globals.js';
import { ACTIVATION_STICKY, ACTIVATION_TRANSIENT, opaqueOriginRefusal } from './document-origin.js';
import { parseURL } from './url-parse.js';
import { dom, hostSteps, listIndexOf, listMap, pageList } from './engine.js';
import { USER_AGENT_STRING, APP_VERSION } from './generated/engine/navigator.js';

// (…a stream of any realm's, by its brand: not the `ReadableStream` its page may have replaced)
const isReadableStream = interfaceCheck('ReadableStream');

// The network the user agent says it is on (WICG Network Information, with Save Data's hint): a fast, unmetered one,
// which adaptive-loading and lazy-image libraries read to choose a quality. It never changes, so `change` never fires —
// but a page listens all the same.
const NetworkInformation = defineNetworkInformation(EventTarget, {
  get_effectiveType: () => '4g',
  get_downlink: () => 10,
  get_rtt: () => 50,
  get_saveData: () => false,
  installEventHandlers: installEventHandlerAttrs
});
exposeInterface('NetworkInformation', NetworkInformation);

// Whether the window has transient activation (which an activation-gated API like showPicker consumes) and sticky
// activation (HTML §6.4.3) — the engine's (user_activation.rs).
const UserActivation = defineUserActivation({
  get_hasBeenActive: () => dom.userActivation(ACTIVATION_STICKY),
  get_isActive: () => dom.userActivation(ACTIVATION_TRANSIENT)
});
exposeInterface('UserActivation', UserActivation);

// No camera or microphone: no device enumerated, and a capture refused as a headless browser with no media permission
// refuses it — but a request for no kind of media at all a TypeError first, as Media Capture's
// getUserMedia() steps say, before any permission is asked.
const MediaDevices = defineMediaDevices(EventTarget, {
  enumerateDevices: () => resolvedPromise(pageList()),
  getSupportedConstraints: () => ({}),
  getUserMedia(_, constraints) {
    if (!constraints.audio && !constraints.video) {
      return rejectedPromise(new TypeError("Failed to execute 'getUserMedia' on 'MediaDevices': At least one of audio and video must be requested"));
    }
    return rejectedPromise(new DOMException('Permission denied', 'NotAllowedError'));
  },
  installEventHandlers: installEventHandlerAttrs
});
exposeInterface('MediaDevices', MediaDevices);

// No codec decodes or encodes anything here: every configuration unsupported, so a page falls back to its baseline path.
const unsupported = () => resolvedPromise({ supported: false, smooth: false, powerEfficient: false });
const MediaCapabilities = defineMediaCapabilities({ decodingInfo: unsupported, encodingInfo: unsupported });
exposeInterface('MediaCapabilities', MediaCapabilities);

// What the navigator says of the user agent, the engine's (navigator.rs): its user agent string and the `appVersion`
// taken from it, and whether it is online.
const navigatorState = {
  appName:    'Netscape',
  platform:   'Linux x86_64',
  language:   'en-US',
  languages:  Object.freeze(['en-US', 'en']),   // (…a FrozenArray, the same each time)
  cookieEnabled: true,
  clipboard,
  // navigator.serviceWorker — a real ServiceWorkerContainer: sw-client.js.
  serviceWorker: serviceWorkerContainer,
  // (…the Permissions API's and the Geolocation API's, geolocation.js)
  permissions,
  geolocation,
  hardwareConcurrency: 4,
  maxTouchPoints: 0,
  pdfViewerEnabled: true,
  // Device Memory API — a coarse RAM hint in GiB, capped at 8 by the
  // spec. Static value; some analytics / adaptive-loading libraries
  // read it before deciding how much to prefetch.
  deviceMemory: 8,
  // Global Privacy Control — a boolean opt-out signal. We are not a
  // GPC-enabled client, so report `false`.
  globalPrivacyControl: false,
  // `sendBeacon` is what analytics libraries (Ahoy.js, Segment) use
  // to POST a payload at page-unload time without blocking
  // navigation. Routed through fetch()'s keepalive path: the eager
  // dispatch happens inside the fetch() call itself (the detached
  // thread only OUTLIVES teardown), and the settle loop drains its
  // completion — so the assertion that follows a click still sees
  // the POST through, and a controlling service worker observes the
  // request (destination ''). Without this method,
  // `typeof navigator.sendBeacon === "undefined"` makes Ahoy.js's
  // `canTrackNow()` return false and the code falls back to
  // `setTimeout(trackEvent, 1000)`, which a fast synchronous test
  // never advances past.
  sendBeacon(url, data) {
    // Beacon "sendBeacon" step 3: `url` parsed against the relevant settings object's API base URL (its document's base
    // URL) — a failure, or a URL whose scheme is not "http" or "https", a TypeError thrown synchronously (before the
    // fire-and-forget fetch), OUTSIDE the catch below, which swallows network errors into `false`.
    const parsed = parseURL(url, apiBaseURL());
    if (parsed === null) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Invalid URL");
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Beacons are only supported over HTTP(S).");
    }
    // A ReadableStream body is not a valid beacon payload (spec: TypeError,
    // synchronously — before any quota/queue decision).
    if (isReadableStream(data)) {
      throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Streams are not supported");
    }
    try {
      return beacon(url, data);
    } catch (_) { return false; }
  },
  connection: new NetworkInformation(PLATFORM),
  userActivation: new UserActivation(PLATFORM),
  mediaDevices: new MediaDevices(PLATFORM),
  mediaCapabilities: new MediaCapabilities(PLATFORM)
};

// What a user agent says of itself — NavigatorID's, in Chrome's compatibility mode (HTML §8.9.1.1: no Gecko `oscpu` or
// `taintEnabled`), its languages, connectivity and hardware — for a window's Navigator and a worker's WorkerNavigator
// alike (worker-globals.js), from the state above: `appVersion` the user agent after its `Mozilla/`, as Chrome's is.
export const navigatorIdentity = {
  get_appCodeName: () => 'Mozilla',
  get_appName: () => navigatorState.appName,
  get_appVersion: () => dom.userAgent(APP_VERSION),
  get_platform: () => navigatorState.platform,
  get_product: () => 'Gecko',
  get_userAgent: () => dom.userAgent(USER_AGENT_STRING),
  get_language: () => navigatorState.language,
  get_languages: () => navigatorState.languages,
  get_onLine: () => dom.onLine(),
  get_hardwareConcurrency: () => navigatorState.hardwareConcurrency,
  get_deviceMemory: () => navigatorState.deviceMemory,
  get_globalPrivacyControl: () => navigatorState.globalPrivacyControl,
  get_connection: () => navigatorState.connection,
  get_locks: () => lockManager(),
  get_permissions: () => navigatorState.permissions,
  get_mediaCapabilities: () => navigatorState.mediaCapabilities,
  // (…none for a document of an opaque origin, a SecurityError: the spec silent, Chrome's words, measured — a `data:`
  // document's no member at all, as it is no secure context: secure-context.js)
  get_serviceWorker() {
    const why = opaqueOriginRefusal({
      sandboxed: "Service worker is disabled because the context is sandboxed and lacks the 'allow-same-origin' flag.",
      other:     'Access to service workers is denied in this document origin.'
    });
    if (why) throw new DOMException(`Failed to read the 'serviceWorker' property from 'Navigator': ${why}`, 'SecurityError');
    return navigatorState.serviceWorker;
  }
};
// …and the user agent a test sets (Capybara's `default_user_agent`, browser.rb), which the driver tells every realm it
// makes — each window's, frame's and worker's navigator answers it, as its requests send it.
hostSteps.setUserAgent = (ua) => dom.setUserAgent(String(ua));

// The Navigator interface (HTML §8.9.1), generated from its IDL with the partials implemented here: the page's one
// navigator — any realm's, by its slots, which carry the realm it is of (`ownRealm` below).
const REALM = {};
// `navigator.plugins` and `navigator.mimeTypes` (HTML §8.9.1.6 "PDF viewing support"), generated from their IDL. This
// user agent views PDFs inline — its "PDF viewer supported" true, as Chrome's and Firefox's are (HTML leaves it to the
// user agent; a PDF navigation makes its viewer's document: mime.rs `Load::Inline`) — so they are HTML's fixed lists:
// the PDF viewer plugins, five generic names, each listing the two PDF viewer MIME types, which are the same two objects
// `mimeTypes` lists, each enabled by the first plugin. Each object made once, for the navigator's life ([SameObject]),
// its entries by index and by name.
const PDF_PLUGIN_NAMES = ['PDF Viewer', 'Chrome PDF Viewer', 'Chromium PDF Viewer', 'Microsoft Edge PDF Viewer', 'WebKit built-in PDF'];
const PDF_MIME_TYPES = ['application/pdf', 'text/pdf'];
const PDF_DESCRIPTION = 'Portable Document Format';
let pdfPlugins = [], pdfMimeTypes = [];
const byIndex = (list) => (s, i) => list()[i] ?? null;
const byName = (list, names) => (s, name) => list()[listIndexOf(names, name)] ?? null;
const pluginArray = definePluginArray({
  init() {},
  refresh() {},
  get_length: () => pdfPlugins.length,
  item: byIndex(() => pdfPlugins),
  namedItem: byName(() => pdfPlugins, PDF_PLUGIN_NAMES),
  supportedNames: () => PDF_PLUGIN_NAMES
});
const mimeTypeArray = defineMimeTypeArray({
  init() {},
  get_length: () => pdfMimeTypes.length,
  item: byIndex(() => pdfMimeTypes),
  namedItem: byName(() => pdfMimeTypes, PDF_MIME_TYPES),
  supportedNames: () => PDF_MIME_TYPES
});
const plugin = definePlugin({
  init(s, name) { s.name = name; },
  get_description: () => PDF_DESCRIPTION,
  get_filename: () => 'internal-pdf-viewer',
  get_length: () => pdfMimeTypes.length,
  item: byIndex(() => pdfMimeTypes),
  namedItem: byName(() => pdfMimeTypes, PDF_MIME_TYPES),
  supportedNames: () => PDF_MIME_TYPES
});
const mimeType = defineMimeType({
  init(s, type) { s.type = type; },
  get_description: () => PDF_DESCRIPTION,
  get_suffixes: () => 'pdf',
  get_enabledPlugin: () => pdfPlugins[0]
});
pdfPlugins = listMap(PDF_PLUGIN_NAMES, (name) => plugin.create(name));
pdfMimeTypes = listMap(PDF_MIME_TYPES, (type) => mimeType.create(type));
const plugins = pluginArray.create(), mimeTypes = mimeTypeArray.create();
exposeInterface('PluginArray', pluginArray.interface);
exposeInterface('MimeTypeArray', mimeTypeArray.interface);
exposeInterface('Plugin', plugin.interface);
exposeInterface('MimeType', mimeType.interface);
const NAVIGATOR_IMPL = {
  ...navigatorIdentity,
  get_productSub: () => '20030107',
  get_vendor: () => 'Google Inc.',
  get_vendorSub: () => '',
  get_cookieEnabled: () => navigatorState.cookieEnabled,
  get_pdfViewerEnabled: () => navigatorState.pdfViewerEnabled,
  get_plugins: () => plugins,
  get_mimeTypes: () => mimeTypes,
  javaEnabled: () => false,
  get_maxTouchPoints: () => navigatorState.maxTouchPoints,
  get_userActivation: () => navigatorState.userActivation,
  get_clipboard: () => navigatorState.clipboard,
  get_geolocation: () => navigatorState.geolocation,
  get_mediaDevices: () => navigatorState.mediaDevices,
  get_credentials: () => credentials,
  getGamepads: () => pageList(),
  vibrate: () => false,
  sendBeacon: (self, url, data) => navigatorState.sendBeacon(url, data),
  // (…no protocol-handler registry: the call is taken, its arguments converted, and nothing kept)
  registerProtocolHandler: () => {},
  unregisterProtocolHandler: () => {}
};
// (…its members its realm's, whichever realm's member is called on it — HTML's "this's relevant global object's":
// webidl.js `ownRealm` — a frame's getter called on the page's navigator answering the page's objects, the page's on a
// detached frame's the frame's)
const Navigator = defineNavigator({
  init(slots) { slots.realm = REALM; },
  ...ownRealm(REALM, 'Navigator', (o) => slotsOf(o, 'Navigator'), NAVIGATOR_IMPL)
});
export const navigator = new Navigator(PLATFORM);
// (…and `doNotTrack`, which the spec dropped and Chrome still answers: null, no preference)
Object.defineProperty(Navigator.prototype, 'doNotTrack', { __proto__: null,
  ...Object.getOwnPropertyDescriptor(class { get doNotTrack() { thisIs(this, interfaceCheck('Navigator')); return null; } }.prototype, 'doNotTrack'),
  enumerable: true
});
exposeInterface('Navigator', Navigator);

// The driver's flip of it — the CDP `Network.emulateNetworkConditions(offline: true)` shim's, Browser#online=, the
// browser's for every realm: told as each is made (`changed` false), and as it changes — `online` / `offline` fired at
// the global where it did (a window's, a worker's), so app-level connectivity services (Discourse's
// NetworkConnectivity) react.
hostSteps.setOnline = function (online, changed = true) {
  if (dom.setOnLine(online === true) && changed) fireEvent(globalThis, new Event(online ? 'online' : 'offline'));
};
