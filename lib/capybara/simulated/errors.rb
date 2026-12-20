# frozen_string_literal: true

require 'capybara'

module Capybara
  module Simulated
    # Raised when an Element handle no longer refers to a node attached
    # to the document. Driver lists this as an `invalid_element_error`,
    # so Capybara's `synchronize` wrapper catches it and reloads the
    # cached element.
    class StaleElement < Capybara::ElementNotFound; end

    # Raised when the click point's hit-test lands on an unrelated element
    # painted over the target (WebDriver "element click intercepted") — a
    # modal backdrop mid-exit, a full-page overlay. Listed as an
    # `invalid_element_error`, so Capybara's `synchronize` retries the
    # find+click until the obstruction is gone, exactly as it does for a
    # real driver's ElementClickInterceptedError.
    class ClickIntercepted < Capybara::ElementNotFound; end

    # Raised when `set` targets a control the user cannot reach — an inert one (behind a modal dialog, under `inert`),
    # which takes no focus and so no typing (WebDriver "element not interactable": Element Send Keys refuses an element
    # that is not keyboard-interactable), or clicks one the boxes that clip it hide all of (WebDriver Element Click's "element
    # not interactable"). Retryable as ClickIntercepted is: the dialog may be closing, the box opening.
    class ElementNotInteractable < Capybara::ElementNotFound; end

    # Raised by a find whose selector is none — CSS that does not parse, XPath that does not, names a prefix nothing
    # binds, or is evaluated from a shadow root — in the words of the exception the page's own query would throw, where
    # an empty answer would pass every negative assertion and blame the page for a typo. Listed as an
    # `invalid_element_error`, as Capybara's Selenium driver lists InvalidSelectorError: Capybara's own first try of a
    # query whose `text:` is a Symbol builds an XPath with an empty predicate (`(…)[]`, SelectorQuery#xpath) and counts on
    # the retry, which drops it. So a typo raises this at once on a page with nothing under way (`wait?` false: Capybara
    # retries only a reload that found a new node) and after the wait on one that has.
    class InvalidSelector < Capybara::CapybaraError; end

    # Raised by `save_screenshot` when the page could not be rastered: it painted nothing.
    class ScreenshotFailed < Capybara::CapybaraError; end

    # Raised by `evaluate_script` for an answer that holds itself — a Window, an object with a reference back to it —
    # which no serialization can hand over (WebDriver: a JavaScript error, "cyclic object value").
    class CyclicScriptResult < Capybara::CapybaraError; end
  end
end
