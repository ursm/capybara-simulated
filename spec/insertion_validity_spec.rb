# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What makes an insertion, a replacement or a move valid is the engine's (mutation.rs): a node may not go under one of
# its host-including descendants — through a shadow root's host and a template's contents' template alike — and a
# Document keeps one element and one doctype. Each expectation below is Chrome's.
RSpec.describe 'insertion validity' do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><template id=t><p>x</p></template>']] }) }

  before { session.visit '/' }

  it 'refuses a template into its own contents, and a host into its shadow tree' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), out = [];
        const tryIt = (f) => { try { f(); out.push('ok'); } catch (e) { out.push(e.name); } };
        tryIt(() => t.content.appendChild(t));
        tryIt(() => t.content.firstChild.appendChild(t));
        const h = document.body.appendChild(document.createElement('div'));
        const sr = h.attachShadow({mode: 'open'});
        tryIt(() => sr.appendChild(h));
        tryIt(() => h.appendChild(document.createAttribute('a')));
        tryIt(() => document.appendChild(document.createElement('x')));
        tryIt(() => document.replaceChild(document.createElement('html'), document.documentElement));
        // (…an Attr is in no tree: the reference child is checked before the node's kind)
        tryIt(() => h.insertBefore(document.createAttribute('a'), document.createElement('i')));
        // (…a Document's element child refuses even the node itself, moved)
        tryIt(() => document.moveBefore(document.documentElement, null));
        return out;
      })()
    JS
    expect(got).to eq(%w[HierarchyRequestError HierarchyRequestError HierarchyRequestError HierarchyRequestError HierarchyRequestError ok NotFoundError HierarchyRequestError])
  end

  # What runs as the node leaves its old place, the `navigateerror` of a frame in it whose navigation that ends, may leave the
  # insertion invalid: it is refused then, the node out of its old place (Chrome 159 and Firefox 162 but for the error of a
  # node put elsewhere, Chrome's a NotFoundError).
  it 'refuses an insertion the discarding of a frame in the node has made invalid' do
    session.evaluate_script(<<~JS)
      (() => {
        window.outcome = async (discarded, insert) => {
          const host = document.createElement('div'), old = document.body.appendChild(document.createElement('div'));
          host.innerHTML = '<p><a></a><b></b></p><q></q>';
          const [p, a, b, q] = ['p', 'a', 'b', 'q'].map((name) => host.querySelector(name)), doc = document.implementation.createDocument(null, null);
          const el = old.appendChild(document.createElement('el')), frame = document.createElement('iframe');
          doc.append(doc.createComment(''));
          document.body.append(host);
          await new Promise((loaded) => { frame.src = '/frame'; frame.onload = loaded; el.append(frame); });
          const all = {host, p, a, b, q, el, doc};
          const navigation = frame.contentWindow.navigation;
          navigation.addEventListener('navigate', (e) => e.intercept({ handler: () => new Promise(() => {}) }));
          navigation.navigate('?x').finished.catch(() => {});
          navigation.addEventListener('navigateerror', () => discarded(all), { once: true });
          let threw = 'ok';
          try { insert(all); } catch (e) { threw = e.name; }
          old.remove();
          host.remove();
          return [threw, [...p.children].map((n) => n.localName).join(), el.parentNode?.localName ?? null, doc.childElementCount];
        };
      })()
    JS
    outcomes = {
      '({el, p}) => el.append(p)'                      => '({p, el}) => p.append(el)',
      '({el, host}) => el.append(host)'                => '({p, el, b}) => p.insertBefore(el, b)',
      '({b}) => b.remove()'                            => '({b, el}) => b.before(el)',
      '({a}) => a.remove()'                            => '({b, el}) => b.before(el)',
      '({q, b}) => q.append(b)'                        => '({p, el}) => p.append(el)',
      '({q, el}) => q.append(el)'                      => '({p, el}) => p.append(el)',
      '({p}) => p.remove()'                            => '({p, el}) => p.append(el)',
      '({doc}) => doc.append(doc.createElement("x"))'  => '({doc, el}) => doc.append(el)',
      '({doc}) => doc.prepend(doc.createElement("x"))' => '({doc, el}) => doc.replaceChildren(el)'
    }.map {|discarded, insert| session.evaluate_async_script("outcome(#{discarded}, #{insert}).then(arguments[0])") }
    expect(outcomes).to eq([
      ['HierarchyRequestError', 'a,b', nil, 0],
      ['HierarchyRequestError', 'a,b', nil, 0],
      ['NotFoundError', 'a', nil, 0],
      ['ok', 'el,b', 'p', 0],
      ['ok', 'a,el', 'p', 0],
      ['HierarchyRequestError', 'a,b', 'q', 0],
      ['ok', 'a,b,el', 'p', 0],
      ['HierarchyRequestError', 'a,b', nil, 1],
      ['HierarchyRequestError', 'a,b', nil, 1]
    ])
  end

  it 'refuses the insertion of insertNode() so too, its removal finished' do
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        const left = [];
        customElements.define('x-left', class extends HTMLElement { disconnectedCallback() { left.push('left'); } });
        document.body.insertAdjacentHTML('beforeend', '<p id=p><a></a><b></b></p>');
        const el = document.body.appendChild(document.createElement('x-left')), frame = document.createElement('iframe'), b = p.lastChild;
        await new Promise((loaded) => { frame.src = '/frame'; frame.onload = loaded; el.append(frame); });
        const navigation = frame.contentWindow.navigation;
        navigation.addEventListener('navigate', (e) => e.intercept({ handler: () => new Promise(() => {}) }));
        navigation.navigate('?x').finished.catch(() => {});
        navigation.addEventListener('navigateerror', () => b.remove(), { once: true });
        const range = document.createRange();
        range.setStart(p, 1);
        try { range.insertNode(el); } catch (e) { return [e.name, p.childElementCount, el.isConnected, left.length]; }
      })().then(done);
    JS
    expect(got).to eq(['NotFoundError', 1, false, 1])
  end
end
