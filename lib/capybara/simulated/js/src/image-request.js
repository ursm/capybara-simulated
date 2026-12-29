// Which elements show an image of their own, whose request the engine keeps (image_requests.rs): an `<img>`, an SVG `<image>`
// or `<feImage>`, an `<input type=image>`.

import { isHtml, isSvg } from './constants.js';
import { inputTypeState } from './form-helpers.js';

export const isImageRequestElement = (el) =>
  isHtml(el, 'img') || isSvg(el, 'image') || isSvg(el, 'feImage') || (isHtml(el, 'input') && inputTypeState(el) === 'image');
// …and those that have such a request: a `<video>` too, for its poster frame.
export const hasImageRequest = (el) => isImageRequestElement(el) || isHtml(el, 'video');
