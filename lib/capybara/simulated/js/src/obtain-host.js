// The host steps of the engine's own fetches (subresource-host.js `subresourceHost`), handed over by bridge.entry.js: a
// module that needs them reads them here, as an import of subresource-host.js would reorder the bundle's initialisers.
import { hostSteps } from './engine.js';

let host = null;
export const obtainHost = () => host;
// (…and the engine, where no op of the bindings hands it them: a text track's fetch, which a task of its own begins)
hostSteps.obtainHost = obtainHost;
export function setObtainHost(steps) {
  host = steps;
}
