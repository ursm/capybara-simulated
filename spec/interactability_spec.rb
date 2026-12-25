# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What `set` and `send_keys` are refused of ("element not interactable", which Capybara retries): Capybara through
# Selenium, in Chrome 159 and Firefox 162 alike. Typing asks that an element takes the focus, clearing that it is
# displayed too, whatever its opacity; a `set` that clicks — a checkbox it changes, an editing host, what is no field —
# asks what a click does; and a file, a range, a color or a date is set by no user's gesture, hidden or not.
RSpec.describe 'what a driver may set or type into' do
  HOW_HIDDEN = {
    'display'    => 'display: none',
    'visibility' => 'visibility: hidden',
    'opacity'    => 'opacity: 0',
    'no size'    => 'width: 0; height: 0; border: 0; padding: 0',
    'off screen' => 'position: absolute; left: -9999px'
  }.freeze
  # Each field, the value it is set to, and what hides it from: the value, an empty one, the keys.
  FIELDS = {
    '<input class="m">'                    => ['x', ['display', 'visibility'], ['display', 'visibility', 'no size', 'off screen'], ['display', 'visibility']],
    '<textarea class="m"></textarea>'      => ['x', ['display', 'visibility'], ['display', 'visibility', 'no size', 'off screen'], ['display', 'visibility']],
    '<input type="checkbox" class="m">'    => [true, ['display', 'visibility', 'no size', 'off screen'], nil, ['display', 'visibility']],
    '<input type="radio" checked class="m">' => [true, ['display', 'visibility', 'no size', 'off screen'], nil, ['display', 'visibility']],
    '<div contenteditable class="m"></div>' => ['x', ['display', 'visibility', 'no size', 'off screen'], ['display', 'visibility', 'no size', 'off screen'], ['display', 'visibility']],
    '<input type="range" class="m">'       => ['30', [], nil, ['display', 'visibility']],
    '<input type="color" class="m">'       => ['#112233', [], nil, []],
    '<input type="date" class="m">'        => [Date.new(2020, 1, 2), [], nil, ['display', 'visibility']],
    '<input type="file" class="m">'        => [__FILE__, [], nil, nil]
  }.freeze

  around {|example| Capybara.using_wait_time(0) { example.run } }

  def session_for(body)
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!DOCTYPE html><body>#{body}"]] }).tap {|s| s.visit '/' }
  end

  def refused
    yield
    false
  rescue Capybara::Simulated::ElementNotInteractable
    true
  end

  FIELDS.each do |field, (value, set, cleared, typed)|
    it "refuses #{field} as Selenium does, by what hides it" do
      session = session_for('<div id="around"></div>')
      refusals = ->(&act) {
        HOW_HIDDEN.keys.select {|how|
          session.execute_script('around.innerHTML = arguments[0]; around.firstChild.style.cssText = arguments[1]', field, "min-height: 0; #{HOW_HIDDEN[how]}")
          session.execute_script("around.firstChild.textContent = 'ab'") if field.include?('contenteditable') && how != 'no size'
          refused { act.(session.find('.m', visible: :all)) }
        }
      }
      expect(refusals.() {|el| el.set(value) }).to eq(set)
      expect(refusals.() {|el| el.set('') }).to eq(cleared) if cleared
      expect(refusals.() {|el| el.send_keys('a') }).to eq(typed) if typed
    end
  end

  it 'writes nothing it refuses' do
    session = session_for('<input class="m" style="display: none"><script>log = []; for (const t of ["focusin", "keydown", "input", "change"]) document.addEventListener(t, () => log.push(t), true)</script>')
    [-> { session.find('.m', visible: :all).set('x') }, -> { session.find('.m', visible: :all).send_keys('x') }].each do |act|
      expect(&act).to raise_error(Capybara::Simulated::ElementNotInteractable, /<input class="m"> is not displayed/)
    end
    expect(session.evaluate_script("[document.querySelector('.m').value, log]")).to eq(['', []])
  end

  it 'clicks a radio button checked already, and leaves such a checkbox alone' do
    session = session_for('<input type="radio" class="m" checked><input type="checkbox" class="m" checked><script>log = []; for (const t of ["mousedown", "focusin", "click", "input", "change"]) document.addEventListener(t, (e) => log.push(`${e.target.type} ${t}`), true)</script>')
    session.all('.m').each {|el| el.set(true) }
    expect(session.evaluate_script('log')).to eq(['radio mousedown', 'radio focusin', 'radio click'])
  end

  it 'waits for the field to show' do
    session = session_for('<input class="m" style="display: none"><script>onclick = () => setTimeout(() => { document.querySelector(".m").style.display = "" }, 500)</script><button>b</button>')
    session.click_button 'b'
    session.using_wait_time(2) { session.find('.m', visible: :all).set('x') }
    expect(session.find('.m').value).to eq('x')
  end

  it 'types into nothing hidden, disabled or inert, and at the page whatever has the focus' do
    {
      '<div class="m" style="display: none">x</div>'             => true,
      '<button class="m" disabled>x</button>'                    => true,
      '<fieldset disabled><input class="m"></fieldset>'          => true,
      '<input class="m" inert>'                                  => true,
      '<input type="date" class="m" disabled>'                   => true,
      '<input type="range" class="m" disabled>'                  => true,
      '<details><summary>s</summary><input class="m"></details>' => true,
      '<input type="hidden" class="m">'                          => true,

      '<input type="file" class="m" style="display: none">'      => false,
      '<div class="m" tabindex="-1">x</div>'                     => false,
      '<details><summary class="m">s</summary></details>'        => false,
      '<input class="m" readonly>'                               => false,
      '<script>document.body.className = "m"</script>'           => false,
      '<script>document.documentElement.className = "m"</script>' => false,
      '<dialog id="d">x</dialog><script>document.body.className = "m"; d.showModal()</script>'            => false,
      '<dialog id="d">x</dialog><script>document.documentElement.className = "m"; d.showModal()</script>' => false
    }.each do |body, refuses|
      session = session_for(body)
      expect([body, refused { session.find('.m', visible: :all).send_keys(body.include?('file') ? __FILE__ : 'x') }]).to eq([body, refuses])
    end
  end

  it 'clicks nothing `visibility` hides, and changes no checkbox under a page-covering overlay' do
    session = session_for('<button class="m" style="visibility: hidden">x</button><input type="checkbox" id="c"><div style="position: fixed; inset: 0"></div>')
    expect { session.find('.m', visible: :all).click }.to raise_error(Capybara::Simulated::ElementNotInteractable)
    expect { session.find('#c').set(true) }.to raise_error(Capybara::Simulated::ClickIntercepted)
    # (…nothing to click where it stays as it is)
    session.find('#c').set(false)
  end
end
