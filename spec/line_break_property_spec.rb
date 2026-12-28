require 'capybara/simulated'
require_relative 'support/session_teardown'

# `line-break` (CSS Text 3 §5.3): where a line of a text may break, by how strict it says the rules are. Every case is what Chrome 159
# and Firefox 162 both answer (2026-12-28), but for those that name one, whose answer is the text's.
RSpec.describe 'line-break' do
  before do
    @session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0; font: 20px/30px sans-serif }</style><div id="t"></div>
      <script>
        // The text of #t with a | where a line of it ends.
        const lines = () => {
          const walker = document.createTreeWalker(t, NodeFilter.SHOW_TEXT);
          let out = '', y = null;
          for (let node; node = walker.nextNode();) for (let i = 0; i < node.length; i++) {
            const range = document.createRange();
            range.setStart(node, i);
            range.setEnd(node, i + 1);
            const rect = [...range.getClientRects()].pop();
            if (!rect) continue;
            if (y !== null && Math.abs(rect.top - y) > 8) out += '|';
            y = rect.top;
            out += node.data[i];
          }
          return out;
        };
        const lay = (style, markup, lang) => {
          t.style.cssText = style;
          t.lang = lang;
          t.innerHTML = markup;
          return lines();
        };
      </script>
    HTML
    @session.visit '/'
  end

  def lay(style, markup, lang = '')
    @session.evaluate_script("lay(#{style.to_json}, #{markup.to_json}, #{lang.to_json})")
  end

  # (a text of kana 20px wide, in a box that holds one, or two)
  def one(value, markup, lang = '') = lay("width: 20px; line-break: #{value}", markup, lang)
  def two(value, markup, lang = '') = lay("width: 40px; line-break: #{value}", markup, lang)

  it 'holds a small kana and a prolonged sound mark to the letter before it where it is strict' do
    expect(two('strict', 'ああゃいいっうう')).to eq('あ|あゃ|い|いっ|うう')
    expect(one('strict', 'アーカーサー')).to eq('アー|カー|サー')
    expect(one('strict', 'い<b>ー</b>う')).to eq('いー|う')
    %w[auto loose normal].each do |value|
      expect(two(value, 'ああゃいいっうう')).to eq('ああ|ゃい|いっ|うう')
    end
    expect(lay('width: 12px; word-break: break-all; line-break: strict', 'aゃb')).to eq('aゃ|b')
    # (…after punctuation a line may break after too, and to no sign after it)
    expect(two('strict', 'え……っと')).to eq('え……っ|と')
    expect(two('strict', 'ああ!っ')).to eq('あ|あ!っ')
    expect(one('strict', 'カー％')).to eq('カー|％')
  end

  it 'breaks before an iteration mark where it is loose, in any language' do
    ['', 'ja', 'ko'].each do |lang|
      expect(two('loose', '人々ゝいゞヽヾ', lang)).to eq('人々|ゝい|ゞヽ|ヾ')
      expect(two('normal', '人々ゝいゞヽヾ', lang)).to eq('人々ゝ|いゞヽヾ')
    end
    # (…and between two ellipses: Chrome; Firefox breaks before the first alone)
    expect(one('loose', 'あ……い')).to eq('あ…|…|い')
  end

  it 'breaks beside the punctuation and the signs of Chinese and Japanese where it is loose, in those two' do
    loose = {
      'ああ・いい・うう'     => 'ああ|・い|い・|うう',
      'ああ：いい；うう'     => 'ああ|：い|い；|うう',
      'ああ！いい？うう'     => 'ああ|！い|い？|うう',
      'ああ‐いい–うう〜ええ゠' => 'ああ|‐い|い–|うう|〜え|え゠',
      '５０％５０％℃'       => '５０|％５|０％|℃',
      '￥５０￥５０＄５'      => '￥５|０￥|５０|＄５'
    }
    %w[ja zh ja-JP zh-Hant].each do |lang|
      loose.each do |text, broken|
        expect(two('loose', text, lang)).to eq(broken), "#{lang} #{text}"
      end
    end
    # (…a hyphen after an ideograph or a kana alone, and a mark after a sign)
    expect(one('loose', 'あ‐い。–', 'ja')).to eq('あ|‐|い。–')
    expect(one('loose', '$々', 'ja')).to eq('$|々')
    # (…and in no other: the text and Firefox, Chrome taking Korean for one of them)
    expect(two('loose', 'ああ・いい・うう', 'ko')).to eq('あ|あ・|い|い・|うう')
    expect(one('loose', 'ああ<b lang="ja">い・い</b>う・う', 'en')).to eq('あ|あ|い|・|い|う・|う')
  end

  it 'breaks before a wave dash where it is normal, in Chinese and Japanese' do
    expect(two('normal', 'うう〜え', 'ja')).to eq('うう|〜え')
    expect(two('strict', 'うう〜え', 'ja')).to eq('う|う〜|え')
    # (…the same)
    expect(two('normal', 'うう〜え', 'ko')).to eq('う|う〜|え')
  end

  it 'follows the language as it changes' do
    height = ->(lang) { @session.evaluate_script("(t.lang = #{lang.to_json}, t.offsetHeight)") }
    one('loose', 'い・い')
    expect(%w[en ja en].map(&height)).to eq([60, 90, 60])
    # (…of an element around the block too, a shadow host among them)
    one('loose', '<div style="display: flex"><div id="inner">い・い</div></div><div id="host"></div>')
    inner = ->(lang) { @session.evaluate_script("(t.lang = #{lang.to_json}, [inner.offsetHeight, host.offsetHeight])") }
    @session.execute_script("host.attachShadow({mode: 'open'}).innerHTML = '<div>い・い</div>'")
    expect(%w[en ja en].map(&inner)).to eq([[60, 60], [90, 90], [60, 60]])
  end

  # (Chrome's lines, each width that of the vendored font)
  it 'breaks between any two characters where it is anywhere' do
    {
      ['width: 60px', 'abcdefghij klm']                                  => 'abcde|fghij kl|m',
      ['width: 45px', 'aa,bb.cc!dd (ee) "ff"']                           => 'aa,b|b.cc!|dd (|ee) "|ff"',
      ['width: 45px', 'aaa&nbsp;bbb']                                    => "aaa\u00A0|bbb",
      ['width: 45px', 'aaaa&#x2060;bbbb']                                => "aaaa\u2060|bbbb",
      ['width: 25px', "ae\u0301e\u0301"]                                 => "ae\u0301|e\u0301",
      ['width: 45px; word-break: keep-all', '日本<b>語日</b>本']           => '日本|語日|本',
      ['width: 40px', 'ああ。いい、「う」']                                  => 'ああ|。い|い、|「う|」',
      ['width: 25px', '<b>aaa</b><i>bbb</i>']                            => 'aa|ab|bb',
      ['width: 30px', '<span style="white-space: break-spaces">aa    bb</span>'] => 'aa |   b|b',
      ['width: 30px', '<span style="white-space: pre-wrap">aa    bb</span>']     => 'aa    |bb',
      ['width: 30px', '<span style="white-space: nowrap">aaaa bbbb</span>']      => 'aaaa bbbb'
    }.each do |(style, markup), broken|
      expect(lay("#{style}; line-break: anywhere", markup)).to eq(broken), markup
    end
  end

  it 'counts those breaks in the min-content width' do
    width = ->(style, markup) { lay("width: min-content; #{style}", markup) && @session.evaluate_script('t.getBoundingClientRect().width') }
    letter = width.call('', 'b')
    expect(width.call('line-break: anywhere', 'abba.bab')).to be_within(0.02).of(letter)
    expect(width.call('line-break: anywhere', 'ab<b style="font-weight: 400">ba</b>')).to be_within(0.02).of(letter)
    expect(width.call('line-break: strict', 'ああゃい')).to eq(40)
    expect(width.call('line-break: loose', '人々ゝい')).to eq(20)
    # (…as the lines are broken, a soft hyphen before a text of another strictness too)
    lay('width: min-content; line-break: normal', '々(&shy;<b style="line-break: strict">ゃ!</b>')
    expect(@session.evaluate_script('[t.offsetHeight, t.scrollWidth - t.clientWidth]')).to eq([60, 0])
  end
end
