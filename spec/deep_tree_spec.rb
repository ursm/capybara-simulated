# frozen_string_literal: true

require 'open3'
require 'rbconfig'
require_relative 'support/layout_declines'
require_relative 'support/session_teardown'

# A tree nested as deep as a script nests it. The parser stops at 512 levels, as Chrome's and Firefox's do (HTML §13.2.6:
# "practical concerns will likely force user agents to impose nesting depth constraints"); nothing stops a script, and what
# calls itself once a level ends the process where the stack runs out — the main thread's 8 MB, or the 512 KB of a Fiber,
# which is what Capybara's lazy results are filtered on. (At 2,000 levels Chrome's renderer crashes, and Firefox lays out
# no box in the tree; both lay out 1,000.)
#
# Each page in a process of its own: one that ends takes its example with it, not the suite.
RSpec.describe 'A deeply nested tree' do
  # What `asks` prints of a session `s` on a page whose `nest(depth, css)` puts a `<b id=leaf>` that many `<div>`s deep.
  def deep(asks)
    script = <<~RUBY
      require 'capybara/simulated'
      require #{File.expand_path('support/layout_declines', __dir__).inspect}
      page = <<~'HTML'
        <!doctype html><meta charset=utf-8><style>body { margin: 0 }</style><body><script>
          function nest(depth, css = '') {
            let top = document.createElement('b');
            top.id = 'leaf';
            top.textContent = 'leaf';
            for (let i = 0; i < depth; i++) {
              const around = document.createElement('div');
              around.style.cssText = css;
              around.append(top);
              top = around;
            }
            top.id = 'top';
            document.body.append(top);
          }
        </script>
      HTML
      Capybara.default_max_wait_time = 0
      s = Capybara::Session.new(:simulated, ->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
      s.visit '/'
      #{asks}
      declines = LayoutDeclines.of(s.driver)
      abort declines if declines
    RUBY
    out, status = Open3.capture2e(RbConfig.ruby, '-rbundler/setup', '-Ilib', '-e', script, chdir: File.expand_path('..', __dir__))
    raise "the process ended (#{status}): #{out.lines.first(3).join}" unless status.success?
    out.lines(chomp: true)
  end

  it 'is laid out, and again as it changes' do
    expect(deep(<<~'RUBY')).to eq(['18', '36', '0'])
      s.execute_script("nest(8000, 'display: table; line-height: 18px')")
      height = "document.getElementById('top').getBoundingClientRect().height"
      puts s.evaluate_script(height)
      s.execute_script("document.getElementById('leaf').innerHTML = 'a<br>b'")
      puts s.evaluate_script(height)
      s.execute_script("document.getElementById('top').style.display = 'none'")
      puts s.evaluate_script(height)
    RUBY
  end

  it 'is found, hit and read from a Fiber' do
    expect(deep(<<~'RUBY')).to eq(['leaf', 'B', 'leaf', '3000'])
      s.execute_script("nest(3000, 'position: relative; z-index: 0')")
      Fiber.new {
        puts s.find('#leaf').text
        puts s.evaluate_script('document.elementFromPoint(4, 4).tagName')
        puts s.find('#top').text
        puts s.evaluate_script("document.querySelectorAll('div:has(b)').length")
      }.resume
    RUBY
  end

  it 'is broken across columns' do
    expect(deep(<<~'RUBY')).to eq(['50', '2', '2', '10'])
      s.execute_script("document.body.style.cssText = 'columns: 2; column-gap: 0; width: 100px; line-height: 10px'")
      s.execute_script("nest(4000)")
      s.execute_script("document.getElementById('leaf').innerHTML = 'a<br>b<br>c<br>d'")
      puts s.evaluate_script("document.getElementById('top').firstChild.getClientRects()[0].width")
      puts s.evaluate_script("document.getElementById('top').getClientRects().length")
      Fiber.new { puts s.evaluate_script("document.getElementById('leaf').parentNode.getClientRects().length") }.resume
      s.execute_script("document.getElementById('leaf').innerHTML = '<div style=\"column-span: all\">s</div>'")
      s.execute_script("document.body.style.width = 'max-content'")
      puts s.evaluate_script("document.getElementById('leaf').firstChild.getBoundingClientRect().height")
    RUBY
  end

  it 'is styled by a rule that searches it' do
    expect(deep(<<~'RUBY')).to eq(['rgb(255, 0, 0)', 'rgb(0, 0, 0)'])
      s.execute_script("nest(3000)")
      s.execute_script("const style = document.createElement('style'); style.textContent = 'body:has(.on) { color: red }'; document.head.append(style)")
      Fiber.new {
        color = 'getComputedStyle(document.body).color'
        s.execute_script("document.getElementById('leaf').className = 'on'")
        puts s.evaluate_script(color)
        s.execute_script("document.getElementById('leaf').className = ''")
        puts s.evaluate_script(color)
      }.resume
    RUBY
  end

  # (…each group a picture in the last's, as many as nest)
  it 'is painted from a Fiber, each of its boxes an opacity group' do
    expect(deep(<<~'RUBY')).to eq(['true'])
      s.execute_script("nest(3000, 'opacity: 0.999')")
      Fiber.new {
        Dir.mktmpdir {|dir| puts File.size?(s.save_screenshot(File.join(dir, 'deep.png'))).positive? }
      }.resume
    RUBY
  end

  # (…a filter's, a backdrop's, a blend's, a mask's, and the boxes cut to a shape without one)
  it 'is painted from a Fiber, each of its boxes under a graphical effect' do
    effects = ['filter: brightness(0.999)', 'backdrop-filter: invert(1)', 'mix-blend-mode: multiply', 'mask: linear-gradient(red, red)', 'clip-path: inset(0)']
    expect(deep(<<~RUBY)).to eq(effects.map { 'true' })
      #{effects}.each do |css|
        s.execute_script("document.getElementById('top')?.remove(); nest(3000, '\#{css}')")
        Fiber.new {
          Dir.mktmpdir {|dir| puts File.size?(s.save_screenshot(File.join(dir, 'deep.png'))).positive? }
        }.resume
      end
    RUBY
  end

  it 'is a select, a text of an SVG and hosts that delegate focus' do
    expect(deep(<<~'RUBY')).to eq(['z', '1', 'true', 'INPUT'])
      Fiber.new {
        puts s.evaluate_script(<<~JS)
          (() => {
            nest(8000);
            const select = document.createElement('select');
            document.getElementById('leaf').outerHTML = '<option>z</option>';
            select.append(document.getElementById('top'));
            document.body.append(select);
            return [select.value, select.options.length];
          })()
        JS
        puts s.evaluate_script(<<~JS)
          (() => {
            const svg = tag => document.createElementNS('http://www.w3.org/2000/svg', tag);
            const text = svg('text');
            let inner = text;
            for (let i = 0; i < 3000; i++) inner = inner.appendChild(svg('tspan'));
            inner.textContent = 'text';
            document.body.appendChild(svg('svg')).append(text);
            return text.getComputedTextLength() > 0;
          })()
        JS
        puts s.evaluate_script(<<~JS)
          (() => {
            const host = document.createElement('div');
            let root = document.body.appendChild(host).attachShadow({mode: 'open', delegatesFocus: true});
            for (let i = 0; i < 3000; i++) root = root.appendChild(document.createElement('div')).attachShadow({mode: 'open', delegatesFocus: true});
            root.append(document.createElement('input'));
            host.focus();
            let active = document.activeElement;
            while (active.shadowRoot) active = active.shadowRoot.activeElement;
            return active.tagName;
          })()
        JS
      }.resume
    RUBY
  end
end
