// Credential Management's `navigator.credentials` and WebAuthn's PublicKeyCredential, generated from their IDL, for
// security-key / passkey flows. The client and its virtual authenticators are the engine's (webauthn.rs); a test adds
// them by `Browser#webauthn`. Here is what is a JS value: a request's promise and abort signal, and the objects an
// answer is made into, their state in slots, each made by the platform alone.

import { signalAborted, signalReason } from './abort.js';
import { joinAgent } from './engine-notices.js';
import { addAbortAlgorithm, removeAbortAlgorithm } from './events.js';
import {
  defineCredentialsContainer,
  defineAuthenticatorAssertionResponse,
  defineAuthenticatorAttestationResponse,
  defineAuthenticatorResponse,
  defineCredential,
  definePublicKeyCredential
} from './generated/bindings.js';
import {
  IntrinsicPromise,
  PLATFORM,
  registerInterface,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import { cancelTask, queueTask } from './timers.js';
import { dom, hostObject, listSlice } from './engine.js';
import { AUTHENTICATOR_AVAILABLE } from './generated/engine/webauthn.js';

// The session the page's authenticators are of.
let sessionPartition = null;
const session = () => (sessionPartition ??= hostObject.sessionPartition());

// ── Credential (Credential Management §2.2) ─────────────────────────────────────────────────────────────────────────────
const credentialOf = (o) => slotsOf(o, 'Credential');
registerInterface('Credential', (o) => credentialOf(o) !== undefined);
const Credential = defineCredential({
  // (…a credential type with no conditional mediation of its own: none)
  isConditionalMediationAvailable: () => resolvedPromise(false)
});

// ── AuthenticatorResponse and its two kinds (WebAuthn §5.2) ─────────────────────────────────────────────────────────────
// A response's slots: its client data, and — an attestation's — its attestation object with what is read out of it
// (the authenticator data, the credential public key as SubjectPublicKeyInfo and its algorithm, the transports), or — an
// assertion's — its authenticator data, signature and user handle. Each ArrayBuffer is the response's own, made by the
// engine in this realm, the same one every time.
const responseOf = (o) => slotsOf(o, 'AuthenticatorResponse');
const AuthenticatorResponse = defineAuthenticatorResponse({});
const AuthenticatorAttestationResponse = defineAuthenticatorAttestationResponse(AuthenticatorResponse, {
  init(s, answer) {
    s.clientDataJSON = answer.clientDataJSON;
    s.attestationObject = answer.attestationObject;
    s.authenticatorData = answer.authenticatorData;
    s.publicKey = answer.publicKey;
    s.publicKeyAlgorithm = answer.publicKeyAlgorithm;
    s.transports = answer.transports;
  },
  getTransports: (response) => listSlice(responseOf(response).transports),
  getAuthenticatorData: (response) => responseOf(response).authenticatorData,
  getPublicKey: (response) => responseOf(response).publicKey,
  getPublicKeyAlgorithm: (response) => responseOf(response).publicKeyAlgorithm
});
const AuthenticatorAssertionResponse = defineAuthenticatorAssertionResponse(AuthenticatorResponse, {
  init(s, answer) {
    s.clientDataJSON = answer.clientDataJSON;
    s.authenticatorData = answer.authenticatorData;
    s.signature = answer.signature;
    s.userHandle = answer.userHandle;
  }
});

// ── PublicKeyCredential (WebAuthn §5.1) ─────────────────────────────────────────────────────────────────────────────────
// A credential's slots, beyond Credential's: its raw id and response, the attachment of the authenticator that made
// it, and whether it is discoverable, where credProps asked (the one client extension the client answers).
// (…a fresh object each time, as the dictionary converts to one)
const extensionOutputs = (p) => (p.residentKey === undefined ? {} : { credProps: { rk: p.residentKey } });
const PublicKeyCredential = definePublicKeyCredential(Credential, {
  init(s, answer, response) {
    s.id = answer.credentialId;
    s.type = 'public-key';
    s.rawId = answer.rawId;
    s.response = response;
    s.authenticatorAttachment = answer.authenticatorAttachment;
    s.residentKey = answer.residentKey;
  },
  getClientExtensionResults: (credential) => extensionOutputs(slotsOf(credential, 'PublicKeyCredential')),
  toJSON(credential) {
    const c = credentialOf(credential), p = slotsOf(credential, 'PublicKeyCredential');
    return {
      authenticatorAttachment: p.authenticatorAttachment,
      clientExtensionResults: extensionOutputs(p),
      id: c.id,
      rawId: c.id,
      response: dom.webauthnResponseJSON(responseOf(p.response)),
      type: c.type
    };
  },
  isConditionalMediationAvailable: () => resolvedPromise(dom.webauthnClientCapabilities(session()).conditionalGet),
  isUserVerifyingPlatformAuthenticatorAvailable: () => resolvedPromise(dom.webauthnPlatformAuthenticatorAvailable(session())),
  getClientCapabilities: () => resolvedPromise(dom.webauthnClientCapabilities(session())),
  // The options a server sent as JSON, their base64url members ArrayBuffers again (WebAuthn §5.1.8, §5.1.9).
  parseCreationOptionsFromJSON: (_, options) => dom.webauthnOptionsFromJSON(options),
  parseRequestOptionsFromJSON: (_, options) => dom.webauthnOptionsFromJSON(options),
  // A relying party's signals about its credentials (WebAuthn §5.1.10): the engine's, its refusals their rejections.
  signalUnknownCredential(_, options) {
    dom.webauthnSignalUnknownCredential(session(), options);
    return resolvedPromise(undefined);
  },
  signalAllAcceptedCredentials(_, options) {
    dom.webauthnSignalAllAcceptedCredentials(session(), options);
    return resolvedPromise(undefined);
  },
  signalCurrentUserDetails(_, options) {
    dom.webauthnSignalCurrentUserDetails(options);
    return resolvedPromise(undefined);
  }
});

// ── CredentialsContainer (Credential Management §2.3) — Navigator's `credentials` ───────────────────────────────────────
// A request's promise, its steps the engine's (webauthn.rs): `number` the one it made, undefined for a signal already
// aborted, whose reason it rejects with. The authenticators are asked in a task, and again as one becomes available, till
// one answers, its lifetime timer ends it, or its signal does. `credential` makes an answer a Credential.
let askAgain = null;
const authenticatorAvailable = () => { askAgain?.(); };
function signalled(options) {
  return options.signal !== undefined && signalAborted(options.signal);
}
function makeRequest(options, number, credential) {
  if (number === undefined) throw signalReason(options.signal);
  const signal = options.signal, partition = session();
  joinAgent(AUTHENTICATOR_AVAILABLE, AUTHENTICATOR_AVAILABLE, authenticatorAvailable);
  return new IntrinsicPromise((resolve, reject) => {
    const lifetime = dom.webauthnLifetime(number);
    let timer;
    const settle = (how, value) => {
      if (askAgain === ask) askAgain = null;
      if (timer !== undefined) cancelTask(timer);
      if (signal !== undefined) removeAbortAlgorithm(signal, aborted);
      how(value);
    };
    const aborted = () => {
      dom.webauthnCancel(number);
      settle(reject, signalReason(signal));
    };
    const ending = (step) => {
      try {
        return step();
      } catch (e) {
        settle(reject, e);
        return undefined;
      }
    };
    const ask = () => {
      const answer = ending(() => dom.webauthnAsk(partition, number));
      if (answer !== undefined) settle(resolve, answer === null ? null : credential(answer));
    };
    if (signal !== undefined) addAbortAlgorithm(signal, aborted);
    askAgain = ask;
    queueTask(ask);
    if (lifetime !== undefined) timer = queueTask(() => { ending(() => dom.webauthnExpire(number)); }, lifetime);
  });
}
function checkFullyActive() {
  if (!dom.documentFullyActive()) throw new DOMException('The document is not fully active.', 'InvalidStateError');
}
const CredentialsContainer = defineCredentialsContainer({
  create(_, options) {
    const number = dom.webauthnCreate(options, signalled(options));
    return makeRequest(options, number, (answer) => new PublicKeyCredential(PLATFORM, answer, new AuthenticatorAttestationResponse(PLATFORM, answer)));
  },
  get(_, options) {
    const number = dom.webauthnGet(options, signalled(options));
    return makeRequest(options, number, (answer) => new PublicKeyCredential(PLATFORM, answer, new AuthenticatorAssertionResponse(PLATFORM, answer)));
  },
  // (…a public-key credential is stored by its authenticator, never by `store`: a NotSupportedError)
  store() {
    checkFullyActive();
    throw new DOMException('Public-key credentials cannot be stored.', 'NotSupportedError');
  },
  preventSilentAccess() {
    checkFullyActive();
    return resolvedPromise(undefined);
  }
});


// (…the page's credentials container, Navigator's `credentials` (navigator.js))
export const credentials = new CredentialsContainer(PLATFORM);
