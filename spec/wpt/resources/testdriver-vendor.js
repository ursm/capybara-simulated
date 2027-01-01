// In-process WPT gate: no automation backend; testdriver.js is self-contained.
//
// Vendor overrides for testdriver_internal hooks the in-process driver CAN
// answer. `get_computed_label` is the accessible-name computation: for the
// aria-element-reflection tests it is driven entirely by aria-labelledby /
// ariaLabelledByElements, so we implement that branch (the IDL getter already
// drops references that are out of scope, so only valid labels contribute).
(function () {
  if (!window.test_driver) return;

  function labelFromRefs(refs) {
    return Array.from(refs)
      .map(r => ((r.innerText != null ? r.innerText : r.textContent) || '').trim())
      .filter(Boolean)
      .join(' ');
  }
  function accessibleLabel(element) {
    if (!element) return '';
    // aria-labelledby / ariaLabelledByElements: the accessible name is the
    // space-joined text ("name from content") of the valid referenced elements.
    const refs = element.ariaLabelledByElements;
    if (refs && refs.length) return labelFromRefs(refs);
    const ariaLabel = element.getAttribute && element.getAttribute('aria-label');
    if (ariaLabel) return ariaLabel.trim();
    // A PRESENT labelledby that resolved to no elements (dangling id, refs out
    // of scope) still SUPERSEDES the internals default — the element is named
    // "" rather than falling through (element-internals-aria-element-reflection
    // "should supersede"); only a fully-absent surface consults internals.
    if (refs != null) return '';
    // A custom element's ElementInternals supplies the DEFAULT semantics the
    // element's own attributes didn't override (ElementInternals-role).
    const internals = RustyRacer.steps.internalsOf(element);
    if (internals) {
      const irefs = internals.ariaLabelledByElements;
      if (irefs && irefs.length) return labelFromRefs(irefs);
      if (internals.ariaLabel) return String(internals.ariaLabel).trim();
    }
    return '';
  }

  window.test_driver.get_computed_label = function (element) {
    return Promise.resolve(accessibleLabel(element));
  };

  // WebDriver "Get Computed Role": the explicit `role` attribute's first VALID
  // token wins, else the ElementInternals default role. The returned vocabulary
  // is the computed one Chrome reports — a couple of authored roles compute to
  // a different name (img → image, directory → list, presentation → none).
  // Implicit HTML-AAM roles (tag-derived) are not modeled yet: an element with
  // neither surface computes to '' — the vendored consumers only exercise
  // explicit/internals roles.
  const KNOWN_ROLES = new Set([
    'alert', 'alertdialog', 'application', 'article', 'banner', 'blockquote',
    'button', 'caption', 'cell', 'checkbox', 'code', 'columnheader', 'combobox',
    'complementary', 'contentinfo', 'definition', 'deletion', 'dialog',
    'directory', 'document', 'emphasis', 'feed', 'figure', 'form', 'generic',
    'grid', 'gridcell', 'group', 'heading', 'img', 'insertion', 'link', 'list',
    'listbox', 'listitem', 'log', 'main', 'marquee', 'math', 'menu', 'menubar',
    'menuitem', 'menuitemcheckbox', 'menuitemradio', 'meter', 'navigation',
    'none', 'note', 'option', 'paragraph', 'presentation', 'progressbar',
    'radio', 'radiogroup', 'region', 'row', 'rowgroup', 'rowheader',
    'scrollbar', 'search', 'searchbox', 'separator', 'slider', 'spinbutton',
    'status', 'strong', 'subscript', 'superscript', 'switch', 'tab', 'table',
    'tablist', 'tabpanel', 'term', 'textbox', 'time', 'timer', 'toolbar',
    'tooltip', 'tree', 'treegrid', 'treeitem'
  ]);
  const COMPUTED_ROLE_ALIASES = { img: 'image', directory: 'list', presentation: 'none' };
  function validRoleOf(value) {
    for (const tok of String(value).trim().split(/\s+/)) {
      const t = tok.toLowerCase();
      if (KNOWN_ROLES.has(t)) return COMPUTED_ROLE_ALIASES[t] || t;
    }
    return '';
  }
  function computedRole(element) {
    if (!element) return '';
    const attr = element.getAttribute && element.getAttribute('role');
    if (attr) {
      const r = validRoleOf(attr);
      if (r) return r;
    }
    const internals = RustyRacer.steps.internalsOf(element);
    if (internals && internals.role != null) {
      const r = validRoleOf(internals.role);
      if (r) return r;
    }
    return '';
  }

  window.test_driver.get_computed_role = function (element) {
    return Promise.resolve(computedRole(element));
  };

  // `test_driver.set_permission`: the clipboard's, the session's to say (the rest of the Permissions API's answer no
  // test's setting here).
  window.test_driver.set_permission = function (descriptor, state) {
    RustyRacer.steps.setClipboardPermission(descriptor.name, state);
    return Promise.resolve();
  };
  // `test_driver.bless(intent, fn)`: the transient activation of a real click — on a button of the bless's own, as
  // upstream's (which so takes the focus, by a pointer) — then `fn`. An optional 3rd `context` argument blesses ANOTHER
  // window, whose document the button is in.
  window.test_driver.bless = function (intent, fn, context) {
    const doc    = (context || window).document;
    const button = doc.createElement('button');
    button.textContent = `This test requires user interaction. Please click here to allow ${intent}.`;
    (doc.body || doc.documentElement).appendChild(button);
    const clicked = new Promise((resolve) => button.addEventListener('click', resolve));
    return window.test_driver.click(button).then(() => clicked).then(() => {
      button.remove();
      return typeof fn === 'function' ? fn() : null;
    });
  };

  // `test_driver.click` / `test_driver.send_keys` drive a trusted UA action on
  // an element. A real backend routes through WebDriver; the in-process driver
  // exposes the same capabilities its Ruby side uses (the click resolver and the
  // key-send engine) as handle-keyed bridge entry points. We obtain a handle for
  // the passed Node via registerNode, then call them directly — the ones of
  // the window whose document holds it (a frame's element, clicked from its parent,
  // is that frame's to resolve: a realm answers for its own nodes' handles).
  function windowOf(element) {
    const doc = element && (element.ownerDocument || element);
    return (doc && doc.defaultView) || globalThis;
  }

  // Run a backend's action on the next task, as its command comes to it — not in the call: a test that wires up an
  // EventWatcher after it (`Promise.all([send_keys(...), watcher.wait_for(...)])`: historical-search-event) has its
  // listeners there first, and one that calls it in a `load` listener has that event over
  // (navigate-form-userInitiated) — and resolve on a later one, as its reply comes, so what the action queued has run
  // before the test reads state.
  function backendTask(action) {
    return new Promise((resolve, reject) => {
      globalThis.setTimeout(() => {
        try { action(); } catch (e) { reject(e); return; }
        globalThis.setTimeout(resolve, 0);
      }, 0);
    });
  }

  // (…what it sends to a file input are the paths of the files chosen, one to a line: those of the vendored tree, which the
  // server has too)
  async function chooseFiles(element, paths) {
    const { steps } = windowOf(element).RustyRacer;
    const files = await Promise.all(paths.map(async (path) => {
      const response = await fetch(path.replace(/^.*\/spec\/wpt(?=\/)/, ''));
      return {
        // (…its own bytes, as a file system names it)
        path: new TextEncoder().encode(path),
        name: path.replace(/^.*\//, ''),
        size: (await response.arrayBuffer()).byteLength,
        type: (response.headers.get('content-type') || '').replace(/;.*/, ''),
        lastModified: Date.parse(response.headers.get('last-modified')) || 0
      };
    }));
    await backendTask(() => {
      const h = steps.registerNode(element);
      steps.setFiles(h, files);
      steps.setValue(h, files[0].name);
    });
  }

  window.test_driver.send_keys = function (element, keys) {
    if (element.localName === 'input' && element.type === 'file') return chooseFiles(element, String(keys).split('\n'));
    const w = windowOf(element);
    // (…WebDriver runs the focusing steps for the element, which the body, no focusable area, leaves undone: its keys
    // go to what is focused)
    const doc = element.ownerDocument;
    const h = doc && element === doc.body ? 0 : w.RustyRacer.steps.registerNode && w.RustyRacer.steps.registerNode(element);
    // (…WebDriver's "element send keys": the engine reads its keys — a modifier held until the NULL key or the end, the
    // code points WebDriver names keys by — keys.rs `webdriver_keys`)
    return backendTask(() => {
      if (h !== undefined && typeof w.RustyRacer.steps.sendKeys === 'function') w.RustyRacer.steps.sendKeys(h, [{ kind: 'webdriver', value: String(keys == null ? '' : keys) }]);
    });
  };

  window.test_driver.click = function (element) {
    const w = windowOf(element);
    const h = w.RustyRacer.steps.registerNode && w.RustyRacer.steps.registerNode(element);
    // clickResolve runs the trusted mousedown→mouseup→click sequence
    // (+ checkbox/radio activation + focus). leavePending keeps any resulting
    // submit/navigate intent in its pending slot so the driver's drain actions
    // it — this JS-side click discards the return value the Ruby click path
    // would otherwise consume (so without it a target=_blank submit is lost).
    // …at the element's in-view centre point, as WebDriver's: on the option of a list box that is there.
    return backendTask(() => {
      if (!h || typeof w.RustyRacer.steps.clickResolve !== 'function') return;
      const { x, y, width, height } = w.RustyRacer.steps.pointerRect(h);
      w.RustyRacer.steps.clickResolve(h, { clientX: Math.floor(x + width / 2), clientY: Math.floor(y + height / 2) }, { leavePending: true });
    });
  };
})();
