# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML §6.2's VisibilityStateEntry: the states a document's visibility came to, as entries of its performance timeline, which
# web-vitals asks for to tell whether a page was ever hidden. Chrome 159's alone.
RSpec.describe 'visibility-state entries' do
  def visit_page(body = '')
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]] }).tap {|s| s.visit '/' }
  end

  it 'has the state the document was made in, at 0' do
    session = visit_page
    expect(session.evaluate_script(<<~JS)).to eq([['visible', 'visibility-state', 0, 0], true, '[object VisibilityStateEntry]', %w[navigation visibility-state], true, 1])
      (() => {
        const [entry, ...others] = performance.getEntriesByType('visibility-state');
        return [[entry.name, entry.entryType, entry.startTime, entry.duration], others.length === 0 && entry instanceof PerformanceEntry, String(entry),
          performance.getEntries().slice(0, 2).map((e) => e.entryType), PerformanceObserver.supportedEntryTypes.includes('visibility-state'), performance.getEntriesByName('visible').length];
      })()
    JS
  end

  it 'is observed, those before too' do
    expect(visit_page.evaluate_async_script("new PerformanceObserver((list) => arguments[0](list.getEntries().map((e) => e.name))).observe({type: 'visibility-state', buffered: true})")).to eq(['visible'])
  end

  it 'has another as the document is hidden, ahead of visibilitychange' do
    session = visit_page('<iframe id=f srcdoc="text"></iframe>')
    expect(session.evaluate_async_script(<<~JS)).to eq(['pagehide visible', 'visibilitychange visible,hidden later', 'observed hidden'])
      const done = arguments[0], view = f.contentWindow, told = [];
      const names = () => view.performance.getEntriesByType('visibility-state').map((e) => e.name);
      const observer = new view.PerformanceObserver(() => {});
      observer.observe({type: 'visibility-state'});
      view.addEventListener('pagehide', () => told.push(`pagehide ${names()}`));
      view.document.addEventListener('visibilitychange', () => {
        const [first, last] = view.performance.getEntriesByType('visibility-state');
        told.push(`visibilitychange ${names()} ${last.startTime > first.startTime ? 'later' : 'at once'}`, `observed ${observer.takeRecords().map((e) => e.name)}`);
      });
      setTimeout(() => { f.onload = () => done(told); f.srcdoc = 'another'; }, 50);
    JS
  end

  it 'is no worker’s' do
    expect(visit_page.evaluate_async_script("new Worker(URL.createObjectURL(new Blob(['postMessage([PerformanceObserver.supportedEntryTypes.includes(\"visibility-state\"), typeof VisibilityStateEntry, performance.getEntries().length])']))).onmessage = (e) => arguments[0](e.data)")).to eq([false, 'undefined', 0])
  end
end
