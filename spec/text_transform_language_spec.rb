# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The case mappings a language has of its own (casing.rs; CSS Text 3 §2.1, Unicode's SpecialCasing), and the ones that give a
# letter another number of characters, in `innerText`, in the layout and to a caret. Figures of Chrome 159 and Firefox 162
# (2026-12-27), alike but where an example says otherwise.
RSpec.describe 'text-transform by language' do
  let(:session) do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body { margin: 0; font: 20px/30px 'Liberation Sans' } #h > * { white-space: pre }</style><div id=h></div>
      <script>
        const make = (html) => (h.innerHTML = html, h.firstElementChild);
        const cased = (lang, transform, text) => {
          const e = make('<span></span>');
          e.lang = lang; e.style.textTransform = transform; e.textContent = text;
          return e.innerText;
        };
        const width = (e) => Math.round(e.getBoundingClientRect().width);
      </script>
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  def value(script) = session.evaluate_script(script)

  def expect_cased(lang, transform, texts)
    expect(texts.keys.to_h {|text| [text, value("cased(#{lang.to_json}, #{transform.to_json}, #{text.to_json})")] }).to eq(texts)
  end

  it 'has the dotted and the dotless i of Turkish and Azeri' do
    %w[tr az TR-tr].each do |lang|
      expect_cased lang, 'uppercase', 'iıİI' => 'İIİI'
      expect_cased lang, 'lowercase', 'IİIı' => 'ıiıı'
      expect_cased lang, 'capitalize', 'izin ırmak' => 'İzin Irmak'
    end
    expect_cased 'en-tr', 'uppercase', 'i' => 'I'
    expect_cased '', 'uppercase', 'i' => 'I'
    # (…Unicode's, as Chrome; Firefox leaves the dot above beside a dotless one)
    expect_cased 'tr', 'lowercase', "I\u0307" => 'i'
  end

  it 'has the dot a Lithuanian i keeps under an accent' do
    expect_cased 'lt', 'uppercase', "i\u0307 j\u0307\u0301" => "I J\u0301"
    expect_cased 'lt', 'lowercase', "\u00CC \u00CD I\u0300 I J" => "i\u0307\u0300 i\u0307\u0301 i\u0307\u0300 i j"
  end

  it 'has Greek capitals without accents' do
    expect_cased(
      'el',
      'uppercase',
      'ήν'        => 'ΗΝ',
      'ή'         => 'Ή',
      'α ή β'     => 'Α Ή Β',
      'άι άυ'     => 'ΑΪ ΑΫ',
      'ρωμέικα'   => 'ΡΩΜΕΪΚΑ',
      'μαΐου'     => 'ΜΑΪΟΥ',
      "α\u0301"   => 'Α',
      "ι\u0308\u0301" => "Ι\u0308"
    )
    # (…ICU's, as Chrome: Firefox keeps a breathing)
    expect_cased 'el', 'uppercase', 'ᾄδω' => 'ΑΙΔΩ', 'Ὅμηρος' => 'ΟΜΗΡΟΣ'
    expect_cased 'en', 'uppercase', 'ά' => 'Ά'
    expect_cased 'el', 'lowercase', 'ΟΔΟΣ ΣΑΣ' => 'οδος σας'
  end

  it 'has the Dutch IJ' do
    expect_cased 'nl', 'capitalize', 'ijsland aij-ijs "ijs"' => 'IJsland Aij-IJs "IJs"'
    # (…a capital I as a small one: Chrome, where Firefox leaves the j)
    expect_cased 'nl', 'capitalize', 'Ijs' => 'IJs'
    expect_cased 'en', 'capitalize', 'ijs' => 'Ijs'
  end

  # `ß` in capitals is two letters, each as wide as an S, and one character to a Range and a caret.
  it 'lays out a letter whose other case is several' do
    ranges = value(<<~JS)
      (() => {
        const e = make('<span style="text-transform: uppercase">aßbﬁc</span>'), r = document.createRange();
        return [...'aßbﬁc'].map((_, i) => {
          r.setStart(e.firstChild, i); r.setEnd(e.firstChild, i + 1);
          const b = r.getBoundingClientRect();
          return [Math.round(b.left), Math.round(b.width)];
        });
      })()
    JS
    expect(ranges).to eq([[0, 13], [13, 27], [40, 13], [53, 18], [71, 14]])
    expect(value('[1, 9, 37, 45, 61, 81].map((x) => document.caretPositionFromPoint(x, 10).offset)')).to eq([0, 1, 2, 2, 3, 5])
    expect(value(%q{width(make('<input type=button value=straße style="text-transform: uppercase; font: inherit; border: 0; padding: 0">'))})).to eq(93)
    expect(value(%q{width(make('<input value=straße style="field-sizing: content; text-transform: uppercase; font: inherit; border: 0; padding: 0">'))})).to eq(93)
  end

  it 'is laid out again as the language moves' do
    value(%q{(make('<div style="text-transform: lowercase; width: max-content"><b style="font-weight: 400">III</b></div>'), 0)})
    widths = value(<<~JS)
      (() => {
        const e = h.firstElementChild, root = document.documentElement;
        return [() => {}, () => { root.lang = 'tr'; }, () => { root.lang = ''; }, () => { h.lang = 'az'; }, () => { h.removeAttribute('lang'); }].map((step) => {
          step();
          return [width(e), e.innerText];
        });
      })()
    JS
    expect(widths).to eq([[13, 'iii'], [17, 'ııı'], [13, 'iii'], [17, 'ııı'], [13, 'iii']])
  end
end
