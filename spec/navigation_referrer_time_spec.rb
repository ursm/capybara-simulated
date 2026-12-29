# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# When a navigation takes the Referer it sends: a link's as it is followed, ahead of the `navigate` event and `beforeunload`,
# whose listeners may give the document another referrer policy, and a form's as its submission's turn comes, ahead of them
# too. Chrome 159 and Firefox 162 alike, but where a policy is set in the task of the click after it: Chrome, and the text, have
# the click's (Firefox the later one). (2026-12-27.)
RSpec.describe 'the time a Referer is taken' do
  let(:referers) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      referers[env['PATH_INFO']] = env['HTTP_REFERER'] && URI(env['HTTP_REFERER']).path
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><title>#{env['PATH_INFO']}</title><a href=\"/x\">x</a><form action=\"/x\"></form>"]]
    })
  }

  policy = "document.head.insertAdjacentHTML('beforeend', '<meta name=\"referrer\" content=\"no-referrer\">')"
  link   = 'document.links[0].click()'
  form   = 'document.forms[0].submit()'
  {
    "navigation.onnavigate = () => #{policy}; #{link}" => '/page',
    "onbeforeunload = () => #{policy}; #{link}"        => '/page',
    "#{link}; #{policy}"                               => '/page',
    "document.onclick = () => #{policy}; #{link}"      => nil,
    "#{policy}; #{link}"                               => nil,
    "navigation.onnavigate = () => #{policy}; #{form}" => '/page',
    "#{form}; #{policy}"                               => nil
  }.each do |run, referer|
    it "sends #{referer.inspect} for #{run.sub(policy, '(policy)')}" do
      session.visit '/page'
      session.execute_script("setTimeout(() => { #{run} }, 0)")
      expect(session).to have_title('/x')
      expect(referers.fetch('/x')).to eq(referer)
    end
  end

  # …and a form's into a window of its own, with an opener or without: Chrome sends the policy of its submission to one
  # without, where Firefox and the text have its task's (2026-12-29).
  %w[noopener opener].each do |rel|
    it "sends none for a form into a _blank #{rel} window, the policy set after it" do
      session.visit '/page'
      session.execute_script("const f = document.forms[0]; f.target = '_blank'; f.rel = '#{rel}'; setTimeout(() => { #{form}; #{policy} }, 0)")
      session.evaluate_async_script('setTimeout(arguments[0], 200)')
      expect(referers.fetch('/x')).to be_nil
    end
  end

  # …and a frame's as its navigation begins, an XMLHttpRequest's as it is sent: a policy the same task sets after is none of
  # theirs (both, 2026-12-28).
  {
    "document.body.append(Object.assign(document.createElement('iframe'), {src: '/x'})); #{policy}"            => '/page',
    "document.body.insertAdjacentHTML('beforeend', '<iframe src=/x></iframe>'); #{policy}"                    => '/page',
    "#{policy}; document.body.append(Object.assign(document.createElement('iframe'), {src: '/x'}))"            => nil,
    "const x = new XMLHttpRequest(); x.open('GET', '/x'); x.send(); #{policy}"                                => '/page',
    "#{policy}; const x = new XMLHttpRequest(); x.open('GET', '/x'); x.send()"                                => nil
  }.each do |run, referer|
    it "sends #{referer.inspect} for #{run.sub(policy, '(policy)')}" do
      session.visit '/page'
      session.execute_script(run)
      session.evaluate_async_script('setTimeout(arguments[0], 200)')
      expect(referers.fetch('/x')).to eq(referer)
    end
  end

  # A form's submission into a frame, or of a frame's document into any navigable, is a task of its own too: a policy set in the
  # one that submits it is its Referer's, one a timer sets after isn't; and what goes on past its document has the policy that
  # document had (both, 2026-12-28).
  frames = '<iframe name=g src=/page></iframe><iframe name=h src=/page></iframe><form action=/x target=g></form>'
  within = "frames[0].document.head.insertAdjacentHTML('beforeend', '<meta name=referrer content=no-referrer>')"
  {
    "f.submit(); #{policy}"                                                 => nil,
    "f.submit(); setTimeout(() => #{policy}, 0)"                            => '/page',
    "g.submit(); #{within}"                                                 => nil,
    "g.target = '_top'; g.submit(); #{within}"                              => nil,
    "g.target = 'h'; g.submit(); frames[0].location.href = '/y'; #{within}" => nil
  }.each do |run, referer|
    it "sends #{referer.inspect} for #{run.sub(policy, '(policy)').sub(within, '(policy)')}, f into a frame and g of one" do
      session.visit '/page'
      session.execute_script("document.body.insertAdjacentHTML('beforeend', '#{frames}')")
      session.evaluate_async_script('setTimeout(arguments[0], 200)')
      session.execute_script("const f = document.forms[1], g = frames[0].document.forms[0]; #{run}")
      session.has_no_css?('absent')
      expect(referers.fetch('/x')).to eq(referer)
    end
  end
end
