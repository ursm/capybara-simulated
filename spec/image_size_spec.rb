# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An image's `width` / `height` (HTML §4.8.4.4): its content box's where it is being rendered, else its dimension
# attribute's, else its natural size. Chrome, every figure: [id, width, height].
RSpec.describe 'img width and height' do
  let(:app) {
    lambda do |_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset="utf-8"><body>
        <img id=a width=100 height=50 style="width:30px">
        <img id=b width=100 height=50 style="display:none">
        <img id=c width=100 height=50>
        <div style="display:none"><img id=d width=70 height=20 style="width:5px"></div>
        <img id=e style="width:40px;height:10px">
        <img id=f width=100 height=50 style="width:30px;padding:5px;border:2px solid">
      HTML
    end
  }

  it "reads a rendered image's content box, and an unrendered one's attributes" do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_script("['a','b','c','d','e','f'].map((id) => { const i = document.getElementById(id); return [id, i.width, i.height]; })")
    expect(got).to eq([['a', 30, 50], ['b', 100, 50], ['c', 100, 50], ['d', 70, 20], ['e', 40, 10], ['f', 30, 50]])
    expect(session.find('#a')[:width]).to eq(30)
  end

  # …of the document as it is styled when it is read: a sheet written since shows it (Chrome: 100 hidden, then 30 shown).
  it 'reads one under the sheets as they are now' do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const i = document.getElementById('c'), s = document.createElement('style'), out = [];
        s.textContent = '#c { display: none; width: 30px }';
        document.head.append(s);
        out.push(i.width);
        s.textContent = '#c { width: 30px }';
        out.push(i.width);
        return out;
      })()
    JS
    expect(got).to eq([100, 30])
  end

  # …and of a framed one by its own document, whichever realm made it: a frame its container has just widened past an
  # `@media` that hid its images shows them at once (Chrome: 100 hidden, 30 shown, for one the parent made as for one the
  # frame made).
  it 'reads a framed one against its container as it is now, whichever realm made it' do
    child = '<!doctype html><meta charset="utf-8"><style>body { margin: 0 } @media (max-width: 250px) { img { display: none } }</style>'
    page  = '<!doctype html><meta charset="utf-8"><body style="margin:0"><iframe src="/child" style="width:200px;height:100px;border:0"></iframe>'
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/child' ? child : page]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const f = document.querySelector('iframe'), d = f.contentDocument;
        const images = [document.createElement('img'), d.createElement('img')];
        for (const i of images) {
          i.setAttribute('width', '100');
          i.style.width = '30px';
          d.body.append(i);
        }
        const hidden = images.map((i) => i.width);
        f.style.width = '300px';
        return [hidden, images.map((i) => i.width)];
      })()
    JS
    expect(got).to eq([[100, 100], [30, 30]])
  end
end
