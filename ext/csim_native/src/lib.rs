// capybara-simulated's native extension.
//
// One cdylib that bundles the V8 engine (rusty_racer, linked as a library) and the
// native DOM (`mod dom`). Ruby loads THIS .so; it defines the same RustyRacer::*
// surface by calling rusty_racer's own class installer, then registers the native
// DOM to be installed into every realm through rusty_racer's generic hook. The
// engine itself stays a pure V8 binding with no DOM knowledge.

// The Web Animations model: the timeline, animations and their effects' timing; and the ops a JS handle asks it with.
mod abort_signal;
mod adopt;
mod adopted_sheets;
mod agent_clock;
mod agents;
mod animation_ops;
mod animations;
mod anchors;
mod audio;
mod autofocus;
mod av1;
mod backdrops;
mod bidi;
mod blob_data;
mod blob_registry;
mod blob_rules;
mod blob_urls;
mod broadcast_channels;
mod canvas;
mod canvas_filter;
mod canvas_image;
mod canvas_paint;
mod canvas_path;
mod canvas_state;
mod canvas_text;
mod caret;
mod caret_moves;
mod casing;
mod ce_reactions;
mod change_on_blur;
mod character_data;
mod child_list;
mod clip_path;
mod cloning;
mod range_contents;
mod element_references;
mod clone;
mod close_watchers;
mod colour_glyph;
mod compression_streams;
mod connection_steps;
mod content_coding;
mod content_images;
mod content_patching;
mod content_visibility;
mod collections;
mod combobox;
mod command_state;
mod css;
mod css_animations;
mod css_attributes;
mod css_transitions;
mod custom_elements;
mod deep_stack;
mod details;
mod dialogs;
mod displayed;
mod cssom_decl;
mod cssom_rule;
// The native author cascade: a realm's static rules, and one element's winning declarations in one pass.
mod document_encoding;
mod document_init;
mod document_lifecycle;
mod document_members;
mod document_scroll;
mod document_state;
mod documents;
mod dom;
mod dom_matrix;
mod downloads;
mod easing;
mod edit_history;
mod editing;
mod element_flags;
mod editing_blocks;
mod editing_commands;
mod editing_delete;
mod editing_draft;
mod editing_insert;
mod editing_style;
mod editing_terms;
mod element_state;
mod emphasis;
mod error_stacks;
mod event_handlers;
mod event_path;
mod connections;
mod container_queries;
mod event_source_state;
mod extendable_events;
mod font_face_set;
mod font_face_state;
mod font_resolve;
mod focus;
mod focus_update;
// Native text metrics (fontations) — used IN-PROCESS by inline layout (mod layout): a font file registered
// (`font::register_path`) to the handle a family's face is (font_resolve.rs `family_face`).
mod first_letter;
mod font;
// …and whether a web font is one browsers use.
mod font_check;
mod writing_modes;
mod font_faces;
mod form_entries;
mod form_state;
mod fontconfig;
mod system_fonts;
mod fullscreen;
mod geolocation;
mod gvl;
mod geometry;
// HTML's presentational hints: the declarations an element's attributes add to the cascade.
mod highlights;
mod hints;
mod hit_test;
// What the driver reads of an element for Capybara (`node[name]`, `node.value`), off the arena.
mod host_reads;
mod input_value;
mod input_types;
mod interactable;
mod intersection;
mod intersection_observers;
mod observations;
mod html_parse;
mod html_sanitize;
mod html_stream;
mod hyperlinks;
mod data_url;
mod declarative_refresh;
mod event_stream;
mod fetch_request;
mod fetch_rules;
mod headers;
mod idb;
mod idb_databases;
mod image_bitmaps;
mod image_decode;
mod image_encode;
mod image_map;
mod image_requests;
mod drag_and_drop;
mod drag_data_store;
mod paint;
mod paint_timing;
mod panics;
mod perf_timeline;
mod request_state;
mod response_state;
mod http1;
mod response_wire;
mod search_params;
mod select_options;
mod session_history;
mod fetch_chain;
mod navigation_commit;
mod navigate;
mod navigation_fetch;
mod response_headers;
mod isomorphic;
mod worker_script_fetch;
mod worker_creation;
mod worker_host;
mod worker_records;
mod worker_delivery;
mod clock_holds;
mod fetch_hop;
mod fetch_plan;
mod sw_objects;
mod sw_router;
mod system_clipboard;
mod text_setters;
mod ws_frame;
mod ws_handshake;
mod ws_state;
mod url_pattern;
mod view_transitions;
mod smil;
mod smil_style;
mod smil_timing;
mod smil_values;
mod storage_areas;
mod storage_manager;
mod xhr_state;
mod keys;
mod cache_matching;
mod cache_storage;
mod sandbox;
mod sanitizer;
mod scene_order;
mod service_worker;
mod sw_registry;
mod sw_request;
mod insertion_location;
mod integrity;
mod pickers;
mod plugins;
mod pointer;
mod webcrypto;
mod import_map;
mod image_source;
// Layout: the records the walk builds (mod walk) laid out, driven by the `ensureLayout` op (mod walk_ops).
mod keyframes;
mod language;
mod layout;
mod legacy;
mod link_header;
mod link_loads;
mod link_resource;
mod list_box;
mod media;
mod text_tracks;
mod webvtt;
mod media_query_lists;
mod preload_map;
mod reading_flow;
mod realm_identity;
mod message_ports;
mod mime;
mod mixed_content;
mod module_map;
mod motion;
mod multipart;
mod mutation;
mod mutation_observers;
mod foreign_observations;
mod float_shapes;
mod frame_navigation;
mod color_scheme;
mod frame_response;
mod framesets;
mod worker_import;
mod load_gates;
mod navigables;
mod observation_list;
mod namespaces;
mod javascript_urls;
mod location_navigation;
mod navigation_plan;
mod navigation_timing;
mod navigator;
mod node_handle;
mod numbers;
mod node_iterators;
mod offscreen_canvas;
mod ranges;
mod reflect;
mod reflect_keywords;
mod registered_properties;
// Bringing a box into view: the scroll boxes that move, and to where (`scrollIntoView`, a driver's scroll-if-needed).
// What is rendered, and the text it renders (`innerText`, the visible text a driver reads).
mod render_blocking;
mod rendered;
mod script;
mod script_fetch;
mod script_lists;
mod resize_observation;
mod resize_observers;
mod resource_timing;
mod resolved;
mod scroll_anchoring;
mod scroll_boxes;
mod scroll_events;
mod scroll_into_view;
mod scroll_snap;
mod scroll_state;
mod scroll_stirs;
mod scroll_timelines;
mod skipped_scrollers;
mod selection;
mod selector;
mod serialize;
mod sheet_owners;
mod sheets;
mod slots;
// The style engine: stylo over the arena.
mod structured_field;
mod sprites;
mod style;
mod style_fonts;
mod style_sheet_object;
mod sheet_feed;
mod sheet_fetch;
mod subresource_judge;
mod subresource_obtain;
mod subresource_plan;
mod subresources;
mod svg_geometry;
mod svg_image;
mod svg_layers;
mod svg_lengths;
mod svg_paint;
mod svg_stroke;
mod svg_text;
mod svg_text_layout;
mod svg_timelines;
mod svg_values;
mod svg_view;
mod tables;
mod attributes;
mod selected_content;
mod media_document;
mod nonce;
mod permissions_policy;
mod popovers;
mod port_channels;
mod activation;
mod cookie_jar;
mod coop;
mod http_auth;
mod http_cache;
mod keepalive;
mod civil;
mod cors;
mod csp;
mod reporting;
mod counter_styles;
mod counters;
mod temporal_fields;
mod text;
mod text_codec;
mod text_geometry;
mod text_selection;
mod timers;
mod toggle_tasks;
mod selected_coordinates;
mod realm_location;
mod referrer;
mod font_feature_rule;
mod font_files;
mod token_list;
mod top_layer;
mod traversal;
mod typed_om;
mod unload_walks;
// The Unicode classes layout asks of a character, parsed out of the regex that spells them by regex-syntax.
mod unicode;
mod url_ops;
mod user_activation;
mod validity;
mod values;
mod video;
mod viewport;
mod walk;
mod walk_ops;
mod walk_reuse;
mod window_indices;
mod trusted_types;
mod window_mail;
mod wasm;
mod web_locks;
mod webauthn;
mod xml_dtd;
mod xml_parse;
mod xpath;
mod yuv;

use magnus::{Error, Module, Ruby};

#[magnus::init]
fn init(ruby: &Ruby) -> Result<(), Error> {
    // Define RustyRacer::Isolate / Context / Snapshot / … exactly as the standalone
    // gem would — the engine code is the same, only the cdylib owner differs.
    rusty_racer::install_classes(ruby)?;
    // Install the native DOM (its ops, handed to the realm's bindings + its templates)
    // into every realm, main and frames alike, via the engine's DOM-agnostic seam.
    rusty_racer::set_realm_init_hook(dom::install);
    // Build the Unicode class tables now: a regex-syntax feature missing at build time has to surface HERE, at
    // `require`, where magnus turns the panic into a Ruby-level failure that names it — not later on the
    // layout path, which runs inside a V8 `extern "C"` callback where the unwind aborts the process instead.
    unicode::init();
    // …and expose them: the suite checks them against what the JS engine (V8) answers for the same
    // regex, which is the invariant `unicode.rs` rests on. Nothing in the driver itself calls this.
    // fontconfig resolves every font family: a machine without it fails here, saying so, not on the first page.
    fontconfig::require().map_err(|e| Error::new(ruby.exception_load_error(), e))?;
    let native = ruby
        .define_module("Capybara")?
        .define_module("Simulated")?
        .define_module("Native")?;
    native.define_module_function("unicode_class_ranges", magnus::function!(unicode::class_ranges, 1))?;
    // Whether the realms made from now on name their engine ops `__dom` on their globals: a spec's switch, to read the
    // engine's own state off a page (dom.rs `ENGINE_GLOBAL`).
    native.define_module_function("engine_global=", magnus::function!(dom::set_engine_global, 1))?;
    // …and how many panics there were, for a gate that judges a page by its not crashing (panics.rs).
    panics::count();
    native.define_module_function("panics", magnus::function!(panics::panics_for_ruby, 0))?;
    // A form the host submits, as its request: method, URL and body (text_codec.rs, multipart.rs).
    native.define_module_function("form_request", magnus::function!(text_codec::form_request_for_ruby, 5))?;
    // An image resource's bytes decoded to RGBA, on whichever thread fetched them.
    native.define_module_function("decode_image", magnus::function!(image_decode::decode_for_ruby, 1))?;
    // A web font's file unwrapped from its WOFF / WOFF2 container.
    native.define_module_function("font_sfnt", magnus::function!(font::sfnt_for_ruby, 1))?;
    // A font pattern matched by this machine's fontconfig.
    native.define_module_function("font_match", magnus::function!(fontconfig::font_match_for_ruby, 1))?;
    native.define_module_function("font_listed", magnus::function!(fontconfig::font_listed_for_ruby, 1))?;
    // A URL's parts as the URL Standard's parser makes them, the page's own (url_ops.rs).
    native.define_module_function("url_parts", magnus::function!(url_ops::parts_for_ruby, 2))?;
    // …and whether a URL is potentially trustworthy (Secure Contexts §3.2).
    native.define_module_function("potentially_trustworthy_url", magnus::function!(url_ops::potentially_trustworthy_url_for_ruby, 1))?;
    // A `data:` URL's MIME type and body, by Fetch's data: URL processor, the page's too (data_url.rs).
    native.define_module_function("data_url", magnus::function!(data_url::process_for_ruby, 1))?;
    native.const_set("MAX_FRAME_DEPTH", navigables::MAX_FRAME_DEPTH)?;
    // (…and what the page's plan holds, as `ownPlanned` answers it: navigation_plan.rs `OWN_*`)
    native.const_set("OWN_RELOAD", navigation_plan::OWN_RELOAD)?;
    native.const_set("OWN_TRAVERSAL", navigation_plan::OWN_TRAVERSAL)?;
    native.const_set("OWN_FRAMES_PLANNED", navigation_plan::OWN_FRAMES_PLANNED)?;
    native.define_module_function("blob_url_key", magnus::function!(blob_urls::entry_key_for_ruby, 1))?;
    // (…and a window's blob URL registry, which its contexts enter and resolve their URLs in: blob_registry.rs)
    native.define_module_function("blob_window_new", magnus::function!(blob_registry::window_new, 1))?;
    native.define_module_function("blob_registry_clear", magnus::function!(blob_registry::clear, 1))?;
    native.define_module_function("blob_window_dispose", magnus::function!(blob_registry::window_dispose, 1))?;
    native.define_module_function("blob_registry_delete", magnus::function!(blob_registry::delete, 2))?;
    native.define_module_function("blob_registry_revoke_owner", magnus::function!(blob_registry::revoke_owner, 2))?;
    native.define_module_function("blob_registry_copy", magnus::function!(blob_registry::copy, 4))?;
    native.define_module_function("blob_registry_forget_copies", magnus::function!(blob_registry::forget_copies, 1))?;
    native.define_module_function("blob_registry_get", magnus::function!(blob_registry::get_for_ruby, 2))?;
    native.define_module_function("blob_registry_maker", magnus::function!(blob_registry::maker, 2))?;
    native.define_module_function("blob_registry_maker_in_partition", magnus::function!(blob_registry::maker_in_partition, 3))?;
    native.define_module_function("blob_registry_cross_partition?", magnus::function!(blob_registry::cross_partition, 3))?;
    native.define_module_function("blob_registry_get_for_worker", magnus::function!(blob_registry::get_for_worker, 4))?;
    native.define_module_function("blob_registry_revoke_partitioned", magnus::function!(blob_registry::revoke_partitioned, 3))?;
    // The display a window starts out filling (viewport.rs `SCREEN`), the page's `screen` too.
    native.define_module_function("screen_size", magnus::function!(viewport::screen_size_for_ruby, 0))?;
    // The user agent string every request sends and the page's navigator reads (navigator.rs `USER_AGENT`).
    native.define_module_function("user_agent", magnus::function!(navigator::user_agent_for_ruby, 0))?;
    // A live `text/event-stream`'s chunks read into events by a parser kept between them, as the page reads a whole one
    // (event_stream.rs).
    native.define_module_function("event_stream_open", magnus::function!(event_stream::open_for_ruby, 2))?;
    native.define_module_function("event_stream_feed", magnus::function!(event_stream::feed_for_ruby, 2))?;
    native.define_module_function("event_stream_reconnection", magnus::function!(event_stream::reconnection_for_ruby, 1))?;
    native.define_module_function("event_stream_close", magnus::function!(event_stream::close_for_ruby, 1))?;
    // …and what a response, or none, does to an event source's connection (event_source_state.rs).
    native.define_module_function("event_stream_response", magnus::function!(event_source_state::response_for_ruby, 3))?;
    // A WebSocket connection's frames, written and read (ws_frame.rs).
    // A response as the host hands it to the realm that asked for it (response_wire.rs).
    response_wire::define(native)?;
    // …and an HTTP/1.1 response the host reads off a connection itself (http1.rs).
    http1::define(native, ruby)?;
    ws_frame::define(native, ruby)?;
    // …and its opening handshake, asked and judged (ws_handshake.rs).
    ws_handshake::define(native, ruby)?;
    // The page's joint session history, its frames' with it (session_history.rs).
    session_history::define(native, ruby)?;
    worker_host::define(native, ruby)?;
    clock_holds::define(native, ruby)?;
    coop::define(native, ruby)?;
    unload_walks::define(native)?;
    agent_clock::define(native, ruby)?;
    window_mail::define(native, ruby)?;
    http_cache::define(native, ruby)?;
    // A fetch the host makes, step by step: its hops, their headers and cookie site (fetch_plan.rs, fetch_hop.rs), its
    // CORS (cors.rs), HTTP authentication (http_auth.rs) and HTTP cache policy (http_cache.rs).
    fetch_plan::define(native, ruby)?;
    navigate::define(native, ruby)?;
    worker_script_fetch::define(native, ruby)?;
    sw_request::define(native, ruby)?;
    // Each session's CORS-preflight cache, and the headers a CORS response exposes (cors.rs).
    native.define_module_function("cors_preflight_cache_new", magnus::function!(cors::cache_new_for_ruby, 0))?;
    native.define_module_function("cors_preflight_cache_clear", magnus::function!(cors::cache_clear_for_ruby, 1))?;
    native.define_module_function("cors_preflight_cache_drop", magnus::function!(cors::cache_drop_for_ruby, 1))?;
    native.define_module_function("cors_exposed_names", magnus::function!(cors::exposed_names_for_ruby, 3))?;
    // Each session's cookie store (cookie_jar.rs).
    native.define_module_function("cookie_jar_new", magnus::function!(cookie_jar::new_for_ruby, 0))?;
    // …its keepalive requests' bytes in flight, each fetch group's (keepalive.rs)…
    native.define_module_function("keepalive_session_new", magnus::function!(keepalive::session_new_for_ruby, 0))?;
    native.define_module_function("keepalive_reserve", magnus::function!(keepalive::reserve, 3))?;
    native.define_module_function("keepalive_answered", magnus::function!(keepalive::answered, 1))?;
    native.define_module_function("keepalive_release", magnus::function!(keepalive::release, 1))?;
    native.define_module_function("keepalive_groups", magnus::function!(keepalive::groups, 1))?;
    native.define_module_function("keepalive_retire_page", magnus::function!(keepalive::retire_page, 1))?;
    native.define_module_function("keepalive_retire_worker", magnus::function!(keepalive::retire_worker, 2))?;
    native.define_module_function("keepalive_clear", magnus::function!(keepalive::clear, 1))?;
    native.define_module_function("structured_exports_held", magnus::function!(clone::exports_held_for_ruby, 1))?;
    native.define_module_function("structured_drop", magnus::function!(clone::drop_wire_for_ruby, 2))?;
    // …and its HTTP authentication entries (http_auth.rs).
    native.define_module_function("http_auth_new", magnus::function!(http_auth::new_for_ruby, 0))?;
    native.define_module_function("http_auth_clear", magnus::function!(http_auth::clear_for_ruby, 1))?;
    // The HTTP cache's policy (http_cache.rs): what is stored, for how long, and what a 304 updates.
    native.define_module_function("cookie_jar_clear", magnus::function!(cookie_jar::clear_for_ruby, 1))?;
    native.define_module_function("cookie_context", magnus::function!(cookie_jar::context_for_ruby, 3))?;
    native.define_module_function("cookie_jar_set", magnus::function!(cookie_jar::set_for_ruby, 5))?;
    native.define_module_function("cookie_jar_get", magnus::function!(cookie_jar::get_for_ruby, 4))?;
    native.define_module_function("cookie_jar_get_with", magnus::function!(cookie_jar::get_with_for_ruby, 5))?;
    native.define_module_function("cookie_jar_list", magnus::function!(cookie_jar::list_for_ruby, 3))?;
    native.define_module_function("cookie_public_suffix", magnus::function!(cookie_jar::public_suffix_for_ruby, 1))?;
    // The length a response's body is framed by (headers.rs).
    native.define_module_function("message_length", magnus::function!(headers::message_length_for_ruby, 1))?;
    native.define_module_function("link_noopener", magnus::function!(token_list::noopener_for_ruby, 2))?;
    native.define_module_function("site", magnus::function!(realm_location::site_for_ruby, 1))?;
    native.define_module_function("document_response", magnus::function!(response_headers::document_response, 2))?;
    native.define_module_function("document_commit_order", magnus::function!(document_init::commit_order_for_ruby, 0))?;
    native.define_module_function("header_map", magnus::function!(response_headers::header_map_for_ruby, 1))?;
    native.define_module_function("location_fields", magnus::function!(response_headers::location_fields_for_ruby, 1))?;
    native.define_module_function("redirect_locations", magnus::function!(response_headers::redirect_locations_for_ruby, 2))?;
    // A referrer URL, and a Referrer-Policy header's policy (referrer.rs, url_ops.rs).
    native.define_module_function("referrer_url", magnus::function!(referrer::referrer_url_for_ruby, 1))?;
    native.define_module_function("referrer_policy_header", magnus::function!(url_ops::policy_of_header_for_ruby, 1))?;
    native.define_module_function("about_blank_url", magnus::function!(url_ops::about_blank_url_for_ruby, 1))?;
    native.define_module_function("plan_take_kinds", magnus::function!(navigation_plan::plan_take_kinds, 0))?;
    native.define_module_function("frame_route", magnus::function!(navigation_fetch::frame_route, 2))?;
    // Whether a response downloads, and the name it is saved under (downloads.rs).
    native.define_module_function("download_filename", magnus::function!(downloads::filename_for_ruby, 4))?;
    native.define_module_function("default_accept", magnus::function!(fetch_rules::default_accept_for_ruby, 1))?;
    // The request a service worker's fetch event is made of, the host's (sw_request.rs).
    native.define_module_function("content_decoded", magnus::function!(content_coding::decoded_for_ruby, 2))?;
    native.define_module_function("sw_request", magnus::function!(sw_request::sw_request_for_ruby, 1))?;
    native.define_module_function("subresource_plan_under", magnus::function!(subresource_plan::plan_under_for_ruby, 2))?;
    native.define_module_function("subresource_plan_fields", magnus::function!(subresource_plan::fields_for_ruby, 1))?;
    service_worker::define(native, ruby)?;
    // A session's service worker registrations (sw_registry.rs).
    native.define_module_function("sw_partition_new", magnus::function!(sw_registry::partition_new_for_ruby, 0))?;
    native.define_module_function("sw_clear", magnus::function!(sw_registry::clear_for_ruby, 1))?;
    native.define_module_function("sw_any", magnus::function!(sw_registry::any_for_ruby, 1))?;
    native.define_module_function("sw_registrations", magnus::function!(sw_registry::registrations_for_ruby, 1))?;
    native.define_module_function("sw_versions", magnus::function!(sw_registry::versions, 2))?;
    native.define_module_function("sw_claim", magnus::function!(sw_registry::claim_for_ruby, 3))?;
    native.define_module_function("sw_soft_update_later", magnus::function!(sw_registry::soft_update_later_for_ruby, 2))?;
    native.define_module_function("sw_soft_update", magnus::function!(sw_registry::soft_update_for_ruby, 2))?;
    native.define_module_function("sw_soft_update_if_stale", magnus::function!(sw_registry::soft_update_if_stale_for_ruby, 3))?;
    native.define_module_function("sw_answer_wait", magnus::function!(service_worker::answer_wait_for_ruby, 5))?;
    native.define_module_function("sw_hung", magnus::function!(service_worker::hung_for_ruby, 3))?;
    native.define_module_function("sw_fetch_event", magnus::function!(sw_registry::fetch_event_for_ruby, 5))?;
    native.define_module_function("sw_may_claim", magnus::function!(sw_registry::may_claim_for_ruby, 2))?;
    native.define_module_function("sw_job_under_way", magnus::function!(sw_registry::job_under_way_for_ruby, 1))?;
    native.define_module_function("sw_worker_new", magnus::function!(sw_registry::worker_new_for_ruby, 8))?;
    native.define_module_function("sw_note_import", magnus::function!(sw_registry::note_import_for_ruby, 4))?;
    native.define_module_function("sw_worker", magnus::function!(sw_registry::worker, 2))?;
    native.define_module_function("sw_set_worker_state", magnus::function!(sw_registry::set_worker_state_for_ruby, 3))?;
    native.define_module_function("sw_set_worker_fetch", magnus::function!(sw_registry::set_worker_fetch_for_ruby, 3))?;
    native.define_module_function("sw_worker_live", magnus::function!(sw_registry::worker_live_for_ruby, 2))?;
    native.define_module_function("sw_worker_activated", magnus::function!(sw_registry::worker_activated_for_ruby, 2))?;
    native.define_module_function("sw_match_worker", magnus::function!(sw_registry::match_worker_for_ruby, 4))?;
    native.define_module_function("sw_worker_client_controller", magnus::function!(sw_registry::worker_client_controller_for_ruby, 5))?;
    native.define_module_function("sw_note_client", magnus::function!(sw_registry::note_client_for_ruby, 9))?;
    native.define_module_function("sw_client_owner", magnus::function!(sw_registry::client_owner_for_ruby, 2))?;
    native.define_module_function("sw_forget_window", magnus::function!(sw_registry::forget_window_for_ruby, 2))?;
    native.define_module_function("sw_queue_client_nav", magnus::function!(sw_registry::queue_client_nav_for_ruby, 5))?;
    native.define_module_function("sw_client_navs_queued", magnus::function!(sw_registry::client_navs_queued_for_ruby, 2))?;
    native.define_module_function("sw_take_client_navs", magnus::function!(sw_registry::take_client_navs_for_ruby, 2))?;
    native.define_module_function("sw_client_nav_visible", magnus::function!(sw_registry::client_nav_visible_for_ruby, 3))?;
    native.define_module_function("sw_realm_key", magnus::function!(sw_registry::realm_key_for_ruby, 2))?;
    native.define_module_function("sw_realm_owner", magnus::function!(sw_registry::realm_owner_for_ruby, 1))?;
    native.define_module_function("sw_set_active_window", magnus::function!(sw_registry::set_active_window_for_ruby, 2))?;
    native.define_module_function("sw_discard_reserved_client", magnus::function!(sw_registry::discard_reserved_client_for_ruby, 2))?;
    native.define_module_function("sw_forget_client", magnus::function!(sw_registry::forget_client_for_ruby, 2))?;
    native.define_module_function("sw_clients", magnus::function!(sw_registry::clients_for_ruby, 1))?;
    native.define_module_function("sw_set_focus", magnus::function!(sw_registry::set_focus_for_ruby, 3))?;
    native.define_module_function("csp_request_blocked", magnus::function!(csp::request_blocked_for_ruby, 3))?;
    native.define_module_function("csp_response_hashed", magnus::function!(csp::response_hashed_for_ruby, 5))?;
    native.define_module_function("sw_schedule_job", magnus::function!(sw_registry::schedule_job_for_ruby, 13))?;
    native.define_module_function("sw_run_job", magnus::function!(sw_registry::run_job_for_ruby, 2))?;
    native.define_module_function("sw_job", magnus::function!(sw_registry::job_for_ruby, 2))?;
    native.define_module_function("sw_job_fetched", magnus::function!(sw_registry::job_fetched_for_ruby, 5))?;
    native.define_module_function("sw_job_spawned", magnus::function!(sw_registry::job_spawned_for_ruby, 3))?;
    native.define_module_function("sw_job_evaluated", magnus::function!(sw_registry::job_evaluated_for_ruby, 4))?;
    native.define_module_function("sw_job_worker_gone", magnus::function!(sw_registry::job_worker_gone_for_ruby, 2))?;
    native.define_module_function("sw_queued_jobs", magnus::function!(sw_registry::queued_jobs_for_ruby, 1))?;
    native.define_module_function("sw_phase_ended", magnus::function!(sw_registry::phase_ended_for_ruby, 4))?;
    native.define_module_function("sw_hold", magnus::function!(sw_registry::hold_for_ruby, 4))?;
    native.define_module_function("sw_worker_unmade", magnus::function!(sw_registry::worker_unmade_for_ruby, 3))?;
    native.define_module_function("sw_claim_order", magnus::function!(sw_registry::claim_order_for_ruby, 2))?;
    native.define_module_function("sw_own_evaluated", magnus::function!(sw_registry::own_evaluated_for_ruby, 2))?;
    native.define_module_function("sw_own_fire", magnus::function!(sw_registry::own_fire_for_ruby, 3))?;
    native.define_module_function("sw_own_settled", magnus::function!(sw_registry::own_settled_for_ruby, 3))?;
    native.define_module_function("sw_own_abandoned", magnus::function!(sw_registry::own_abandoned_for_ruby, 2))?;
    native.define_module_function("sw_step", magnus::function!(sw_registry::step_for_ruby, 2))?;
    native.define_module_function("sw_continue", magnus::function!(sw_registry::continue_for_ruby, 2))?;
    native.define_module_function("sw_try_activate", magnus::function!(sw_registry::try_activate_for_ruby, 2))?;
    native.define_module_function("sw_try_activate_waiting", magnus::function!(sw_registry::try_activate_waiting_for_ruby, 1))?;
    native.define_module_function("sw_queued_steps", magnus::function!(sw_registry::queued_steps_for_ruby, 1))?;
    native.define_module_function("sw_try_clear", magnus::function!(sw_registry::try_clear_for_ruby, 1))?;
    native.define_module_function("sw_defer_navigation", magnus::function!(sw_registry::defer_navigation_for_ruby, 1))?;
    native.define_module_function("sw_retry_navs", magnus::function!(sw_registry::retry_navs_for_ruby, 1))?;
    native.define_module_function("sw_forget_worker", magnus::function!(sw_registry::forget_worker_for_ruby, 2))?;
    native.define_module_function("sw_forget_activating", magnus::function!(sw_registry::forget_activating_for_ruby, 2))?;
    native.define_module_function("sw_update_via_cache", magnus::function!(sw_registry::update_via_cache_for_ruby, 3))?;
    native.define_module_function("sw_navigation_preload", magnus::function!(sw_registry::navigation_preload_for_ruby, 3))?;
    native.define_module_function("cors_safelisted_request_header", magnus::function!(fetch_rules::cors_safelisted_request_header_for_ruby, 2))?;
    native.define_module_function("cors_safelisted_response_header", magnus::function!(fetch_rules::cors_safelisted_response_header_for_ruby, 1))?;
    native.define_module_function("http_token", magnus::function!(fetch_rules::http_token_for_ruby, 1))?;
    native.define_module_function("javascript_content", magnus::function!(script::javascript_content_for_ruby, 1))?;
    native.define_module_function("compilation_cache_clears", magnus::function!(script::compilation_cache_clears, 0))?;
    native.define_module_function("referring_number", magnus::function!(module_map::referring_number_for_ruby, 2))?;
    native.define_module_function("module_response", magnus::function!(module_map::module_response_for_ruby, 4))?;
    native.define_module_function("module_destination", magnus::function!(module_map::destination, 1))?;
    // What a module script of a module type compiles as (module_map.rs).
    // A driver session's IndexedDB, Cache Storage, Web Locks, system clipboard and emulated position: a new partition of
    // their registries (idb_databases.rs, cache_storage.rs, web_locks.rs, system_clipboard.rs, geolocation.rs), cleared
    // as the session resets — and whether an agent of it has notices to take (agents.rs), its event loop work.
    native.define_module_function("session_partition_new", magnus::function!(session_partition_new, 0))?;
    native.define_module_function("session_partition_clear", magnus::function!(session_partition_clear, 1))?;
    // A session's virtual WebAuthn authenticators (webauthn.rs), as the driver's commands reach them.
    native.define_module_function("webauthn_add_authenticator", magnus::function!(webauthn::add_authenticator_for_ruby, 2))?;
    native.define_module_function("webauthn_remove_authenticator", magnus::function!(webauthn::remove_authenticator_for_ruby, 2))?;
    native.define_module_function("webauthn_add_credential", magnus::function!(webauthn::add_credential_for_ruby, 3))?;
    native.define_module_function("webauthn_remove_credential", magnus::function!(webauthn::remove_credential_for_ruby, 3))?;
    native.define_module_function("webauthn_credentials", magnus::function!(webauthn::credentials_for_ruby, 2))?;
    native.define_module_function("webauthn_set_user_verified", magnus::function!(webauthn::set_user_verified_for_ruby, 3))?;
    native.define_module_function("agent_notices_pending", magnus::function!(agents::pending, 1))?;
    // (…and a worker's token, its agents' owner, and its agents gone as it is reaped)
    native.define_module_function("agent_owner_new", magnus::function!(agents::owner_new, 0))?;
    native.define_module_function("agents_drop_owner", magnus::function!(agents::drop_owner, 1))?;
    // …and its MessagePort channels across isolates (port_channels.rs), every window's and worker's.
    native.define_module_function("port_end_here", magnus::function!(port_channels::here, 5))?;
    native.define_module_function("port_end_gone", magnus::function!(port_channels::gone, 6))?;
    native.define_module_function("port_redeliver", magnus::function!(port_channels::redeliver, 3))?;
    native.define_module_function("port_end_closed", magnus::function!(port_channels::closed, 2))?;
    native.define_module_function("port_post", magnus::function!(port_channels::post, 3))?;
    native.define_module_function("port_forget_window", magnus::function!(port_channels::forget_window, 2))?;
    native.define_module_function("port_forget_worker", magnus::function!(port_channels::forget_worker, 3))?;
    native.define_module_function("port_channels_clear", magnus::function!(port_channels::clear, 1))?;
    native.define_module_function("storage_partition_new", magnus::function!(storage_areas::partition_new, 0))?;
    native.define_module_function("storage_clear", magnus::function!(storage_areas::clear, 1))?;
    Ok(())
}

// A new driver session's partition of the storage registries — the process's, never one a session before had…
fn session_partition_new() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}
// …and its IndexedDB databases, its caches, its lock managers, its clipboard, its emulated position, its virtual
// authenticators and the messages its isolates carried out and none brought in deleted.
fn session_partition_clear(partition: u64) {
    idb_databases::clear(partition);
    cache_storage::clear(partition);
    web_locks::clear(partition);
    system_clipboard::clear(partition);
    geolocation::clear(partition);
    webauthn::clear(partition);
    clone::clear(partition);
}
