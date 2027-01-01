require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a document parsed at one base URL keeps it as the base moves — a `<base>` in or out, its `href` written,
# `history.pushState()` — and what is parsed after goes by the new one. Chrome 159's and Firefox 162's answers alike.
RSpec.describe 'a base URL that moves' do
  let(:session) do
    html = '<!DOCTYPE html><meta charset=utf-8><style>#n { background-image: url(k) }</style>' \
           '<div id=a style="background-image: url(s)"></div><div id=n></div>'
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit 'http://www.example.com/' }
  end

  # The paths of the background images `script` pushes to `o`.
  def images(script)
    session.evaluate_script(<<~JS)
      (() => {
        const o = [], path = (el) => o.push(new URL(getComputedStyle(el).backgroundImage.slice(5, -2)).pathname);
        const made = (css) => { const p = document.createElement('p'); p.setAttribute('style', css); return document.body.appendChild(p); };
        const base = document.createElement('base'); base.href = '/x/y/';
        #{script}
        return o;
      })()
    JS
  end

  it 'is what a style attribute written from then on resolves by, and those there are keep the old one' do
    expect(images(<<~JS)).to eq(%w[/s /s /x/y/s /x/y/q /x/y/q])
      document.head.append(base); path(a);
      a.style.color = 'red'; path(a);
      a.style.backgroundImage = 'url(s)'; path(a);
      const p = made('background-image: url(q)'); path(p);
      base.remove(); path(p);
    JS
    expect(images(<<~JS)).to eq(%w[/q /z/r])
      const p = made('background-image: url(q)');
      document.head.append(base); path(p);
      base.href = '/z/'; path(made('background-image: url(r)'));
    JS
  end

  it 'is that of a page that wrote its own URL' do
    expect(images(<<~JS)).to eq(%w[/s /k /s /p/q/s /p/q/z /r/m])
      history.pushState(null, '', '/p/q/'); path(a); path(n);
      a.style.color = 'red'; path(a);
      a.style.backgroundImage = 'url(s)'; path(a);
      const p = made('background-image: url(z)');
      history.pushState(null, '', '/r/'); path(p);
      const style = document.createElement('style');
      style.textContent = '#n { background-image: url(m) !important }';
      document.head.append(style); path(n);
    JS
  end

  it 'leaves what is in a fragment of the document at the one it was parsed at, but not what is in a template' do
    expect(images(<<~JS)).to eq(%w[/q /s /p/q/t])
      const f = document.createDocumentFragment(), q = document.createElement('p'), t = document.createElement('template');
      q.setAttribute('style', 'background-image: url(q)');
      f.append(q);
      t.innerHTML = '<p style="background-image: url(t)">';
      const range = document.createRange();
      range.selectNode(a);
      const taken = range.extractContents(), s = taken.firstChild;
      history.pushState(null, '', '/p/q/');
      document.body.append(f, taken); path(q); path(s);
      const p = t.content.firstChild;
      document.body.append(p); path(p);
    JS
  end

  it 'leaves a style sheet at the one it was parsed at, for what a script writes in it too' do
    expect(images(<<~JS)).to eq(%w[/k /k /j /m])
      document.head.append(base); path(n);
      const style = document.styleSheets[0].cssRules[0].style;
      style.color = 'red'; path(n);
      style.backgroundImage = 'url(j)'; path(n);
      style.cssText = 'background-image: url(m)'; path(n);
    JS
  end

  # (…HTML parses each text where it is set; both engines keep what a style text made, whose `url()` a `var()` took in)
  it 'gives a style text with a var() another element had as the URL moved the base it had there, until a <base> does' do
    expect(images(<<~JS)).to eq(%w[/v /v /x/y/v /p/q/v /p/q/w])
      const css = '--u: url(v); background-image: var(--u)';
      path(made(css));
      history.pushState(null, '', '/p/q/'); path(made(css));
      document.head.append(base); path(made(css));
      base.remove(); path(made(css)); path(made('--u: url(w); background-image: var(--u)'));
    JS
  end
end
