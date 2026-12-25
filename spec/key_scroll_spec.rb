# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The keys that scroll (keys.rs `SCROLL`, scroll_into_view.rs `key_scroll`): what the focus is in — the box round it that
# scrolls that way and has room left, the page past it — by a line, a page, or all the way. How far a line and a page are no
# specification says: Chrome's, 40px and 7/8 of the box, where Firefox has other figures. Which scrolls, and the ends it
# comes to, are Chrome 159's and Firefox 162's, 2026-12-25, but where it says.
RSpec.describe 'the keys that scroll' do
  LINES_TO_SCROLL = '<div style="height:3000px"></div>'

  def scrolled(body, *keys, focus: nil, from: 0)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}</style>#{body}"]] })
    session.visit '/'
    session.execute_script('document.querySelector(arguments[0]).focus()', focus) if focus
    session.execute_script("scrollTo(0, #{from})") if from.positive?
    keys.map {|key|
      session.driver.send_keys(*key)
      session.evaluate_script('[document.getElementById("box")?.scrollTop ?? null, scrollY]')
    }
  end

  def page_scrolled(...)
    scrolled(...).map(&:last)
  end

  it 'scrolls the page by a line, a page, or to its ends' do
    height = 3000 - 768
    expect(page_scrolled(LINES_TO_SCROLL, :down, :up, :page_down, :page_up, :end, :home, :space, [:shift, :space], [:control, :end], [:control, :home])).to eq(
      [40, 0, 672, 0, height, 0, 672, 0, height, 0]
    )
  end

  it 'scrolls the box the focus is in, and the page once that has no room left' do
    box = "<div id=box tabindex=0 style='height:200px;overflow:auto'>#{LINES_TO_SCROLL}</div>#{LINES_TO_SCROLL}"
    expect(scrolled(box, :page_down, :end, :page_down, focus: '#box')).to eq([[175, 0], [2800, 0], [2800, 672]])
  end

  it 'scrolls no box or page that hides its overflow' do
    hidden = "<div id=box tabindex=0 style='height:200px;overflow:hidden'>#{LINES_TO_SCROLL}</div>#{LINES_TO_SCROLL}"
    expect(scrolled(hidden, :page_down, focus: '#box')).to eq([[0, 672]])
    expect(page_scrolled("<style>body{overflow:hidden}</style>#{LINES_TO_SCROLL}", :page_down, :end)).to eq([0, 0])
  end

  it 'scrolls nothing where a listener cancels the key' do
    canceled = "<script>addEventListener('keydown', (e) => e.preventDefault())</script>#{LINES_TO_SCROLL}"
    expect(page_scrolled(canceled, :page_down, :end)).to eq([0, 0])
  end

  # (…a text field's keys its caret's: Firefox — Chrome pages from it)
  it 'scrolls from a checkbox, a file or a colour, not from a text field' do
    %w[checkbox file color].each do |type|
      expect(page_scrolled("<input type=#{type}>#{LINES_TO_SCROLL}", :page_down, focus: 'input')).to eq([672]), type
    end
    expect(page_scrolled("<input>#{LINES_TO_SCROLL}", :page_down, :down, focus: 'input')).to eq([0, 0])
  end

  it "scrolls from a media element's controls by a page, not by the arrows that turn its volume" do
    expect(page_scrolled("<video controls></video>#{LINES_TO_SCROLL}", :down, :page_down, focus: 'video')).to eq([0, 672])
  end

  # (…Chrome, by its driver too, and Firefox but by geckodriver, which shows the element again before each key)
  it 'goes on from a focused element it has scrolled away' do
    expect(page_scrolled("<a href=x>x</a>#{LINES_TO_SCROLL}", :page_down, :page_down, focus: 'a')).to eq([672, 1344])
  end

  it 'comes back to the caret as a key edits a field or an editor that is scrolled away' do
    ['<input value=a>', '<input type=number value=1>', '<textarea>a</textarea>', '<div contenteditable>a</div>'].each do |field|
      ['1', :backspace].each do |key|
        expect(page_scrolled("#{field}#{LINES_TO_SCROLL}", key, focus: 'input, textarea, div', from: 500)).to match([be < 10]), "#{key} in #{field}"
      end
    end
  end

  it 'comes back to the line a key edits at, wherever a listener of its input scrolls' do
    ['', "e.oninput = () => scrollTo(0, 900)", "e.oninput = () => { e.innerHTML = '<div>b</div><div>c</div>'; getSelection().collapse(e.lastChild, 0) }"].each do |listener|
      editor = "<div id=e contenteditable>a</div><script>#{listener}</script>#{LINES_TO_SCROLL}"
      expect(page_scrolled(editor, :enter, focus: '#e', from: 500)).to match([be_between(18, 30)]), listener
    end
  end

  # (…Chrome centres what is focused, Firefox and WebDriver's own scroll too)
  it 'comes back to the caret as the listeners of its input leave it' do
    ['<input id=f>', '<textarea id=f></textarea>', '<div id=f contenteditable></div>'].each do |field|
      moved = "#{field}#{LINES_TO_SCROLL}<input id=g>#{LINES_TO_SCROLL}<script>f.oninput = () => g.focus()</script>"
      expect(page_scrolled(moved, 'a', focus: '#f')).to match([be > 700]), "the focus moved from #{field}"
    end
    ['<input id=f>', '<textarea id=f></textarea>'].each do |field|
      grown = "#{field}#{LINES_TO_SCROLL}<script>f.oninput = () => { const above = document.createElement('div'); above.style.height = '1500px'; document.body.prepend(above) }</script>"
      expect(page_scrolled(grown, 'a', focus: '#f')).to match([be_between(700, 1520)]), "content put above #{field}"
    end
  end

  # (…a key that edits nothing leaves its caret waiting for the keys' end; the last line's, 2px short of its line's)
  it 'stays with the caret a later key of the same keys moves away' do
    editor = "<div id=e contenteditable>#{'<p style="margin:0;line-height:20px">text</p>' * 60}</div><div style=\"height:800px\"></div>"
    expect(page_scrolled(editor, [:control, :home], [:backspace, [:control, :end]], focus: '#e')).to eq([0, 1200 - 2 - 768])
  end

  it 'stays for a key that moves no caret' do
    {'<input id=f value=ab>' => :up, '<textarea id=f>ab</textarea>' => :up, '<div id=f contenteditable>ab</div>' => :left}.each do |field, key|
      start = "#{field}#{LINES_TO_SCROLL}<script>f.focus(); f.setSelectionRange?.(0, 0)</script>"
      expect(page_scrolled(start, key, from: 500)).to eq([500]), field
      expect(page_scrolled(start, :right, from: 500)).to match([be < 20]), field
    end
  end

  # (…a date's and a range's, which show no caret, leave it: Chrome, Firefox)
  it 'comes back to no field without a caret' do
    {'date' => :up, 'range' => :right}.each do |type, key|
      expect(page_scrolled("<input type=#{type}>#{LINES_TO_SCROLL}", key, focus: 'input', from: 500)).to eq([500]), type
    end
  end

  it "shows a frame's field in the page around it, and in the frame, as a key edits it" do
    ['<input id=f value=a>', '<textarea id=f>a</textarea>', '<div id=f contenteditable>a</div>'].each do |field|
      frame   = "<body style='margin:0'>#{field}<div style='height:3000px'></div>"
      session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{env['PATH_INFO'] == '/f' ? frame : "<div style='height:100px'></div><iframe src=/f style='height:200px'></iframe><div style='height:3000px'></div>"}"]] })
      session.visit '/'
      session.within_frame session.find('iframe') do
        [[0, 1500], [900, 0], [900, 1500]].each do |inner, outer|
          session.execute_script("f.focus(); scrollTo(0, #{inner}); parent.scrollTo(0, #{outer})")
          session.driver.send_keys('b')
          expect(session.evaluate_script('[parent.scrollY, scrollY]')).to match([outer.zero? ? 0 : be_between(100, 130), be < 10]), "#{field} from #{inner}, #{outer}"
        end
      end
    end
  end

  # (…over HTML's focusing steps, which scroll nothing: Chrome, Firefox)
  it "centres a frame's field Tab goes to, in the page around it too" do
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body style='margin:0'>#{env['PATH_INFO'] == '/f' ? "#{LINES_TO_SCROLL}<input id=f>#{LINES_TO_SCROLL}" : "<input id=before>#{LINES_TO_SCROLL}<iframe src=/f style='height:200px'></iframe>#{LINES_TO_SCROLL}"}"]] })
    session.visit '/'
    session.execute_script('before.focus()')
    session.driver.send_keys(:tab)
    middles = session.evaluate_script(<<~JS)
      (() => {
        const frame = document.querySelector('iframe'), field = frame.contentWindow.f.getBoundingClientRect(), middle = field.top + field.height / 2;
        return [frame.contentWindow.f === frame.contentDocument.activeElement, middle, frame.getBoundingClientRect().top + frame.clientTop + middle];
      })()
    JS
    expect(middles).to match([true, be_within(2).of(100), be_within(2).of(384)])
  end

  it 'stays with the field of a frame the focus went on to' do
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{env['PATH_INFO'] == '/f' ? '<input>' : "<div style='height:100px'></div><iframe src=/f style='height:200px'></iframe><div style='height:3000px'></div><input id=f>"}"]] })
    session.visit '/'
    session.execute_script('f.focus()')
    session.driver.send_keys('a', [:shift, :tab], 'b')
    expect(session.evaluate_script('scrollY')).to eq(0)
  end

  it 'moves the caret of an editing host by a page, and shows it' do
    lines = (1..60).map {|i| "<p>line #{i}</p>" }.join
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><style>*{font:16px/20px "Liberation Sans";margin:0}</style>
      <div id=e contenteditable style="height:200px;overflow:auto">#{lines}</div>
    HTML
    session.visit '/'
    session.execute_script('e.focus(); getSelection().collapse(e.firstChild.firstChild, 3)')
    moved = [:page_down, :page_down, :page_up, :page_up, :page_up].map {|key|
      session.driver.send_keys(key)
      session.evaluate_script(<<~JS)
        (() => {
          const s = getSelection(), caret = s.focusNode.parentNode.getBoundingClientRect(), box = e.getBoundingClientRect();
          return [Number(s.focusNode.data.slice(5)) > 1, caret.top >= box.top - 1 && caret.bottom <= box.bottom + 1];
        })()
      JS
    }
    expect(moved).to eq([[true, true], [true, true], [true, true], [false, true], [false, true]])
  end
end
