# Pipeline Integration and Usability Plan

## Status and scope

Pipeline integration is implemented. CropDeck can configure protocol and command
pipelines, run them after a completed export or on demand, and show their progress in a sequential
queue. The protocol, catalog-driven editor, output collision handling, and queue have automated
tests. Native end-to-end interaction and real-model runs have not yet been completed as release
evidence.

This document tracks remaining pipeline behavior, usability, and verification work. It is not a
release checklist. Packaging `cropdeck-pipeline` with CropDeck, distributing model files, changing
the application version, and publishing a new release are deferred until the pipeline workflow is
well covered and provides enough additional value. The current application looks for
`cropdeck-pipeline` beside its executable and then on `PATH`; users can build it separately. The
current release artifacts contain only CropDeck.

The durable architecture and operating instructions live in [development.md](development.md),
[implementation.md](implementation.md), [workflows.md](workflows.md), and
[pipeline/README.md](../pipeline/README.md). Candidate future tasks live in the
[pipeline roadmap](../pipeline/docs/roadmap.md). This document records the integration boundary,
the behavior that needs verification, and proposed next work without repeating the full protocol
or task catalog.

## Implemented behavior

### Programs and task editing

`cropdeck-pipeline` implements protocol 1 through `describe`, `validate`, `run`, and `fetch`.
Documents can be passed on standard input, and the program emits JSON events for jobs, steps, and
model downloads. Its catalog describes eight tasks: crop, remove background, trim, upscale,
resize, estimate depth, transcribe, and save snapshot. The Pipelines modal builds the step editor
from that catalog, so another protocol-1 program can provide its own tasks and templates. Unknown
steps remain in saved definitions rather than being silently discarded.

The modal supports new, duplicate, delete, import and export, templates, step enablement and
reordering, program validation, model downloads, and manual runs. Command programs take an
executable and an argument list with `{input}`, `{input_stem}`, and `{output_dir}` substitution.
Arguments are passed separately without a shell. CropDeck cannot guarantee that a command program
will avoid overwriting its own files.

Pipeline definitions live in `config.json`. A missing `pipelines` section loads as an empty list,
so the feature remains off until configured. The selected pipeline in the editor is persisted; the
quick-run selection is transient and starts empty on each launch. Settings are currently saved on
application exit, not on each modal edit.

### Output location and safety

An explicit pipeline output directory always wins. If none is set, the job inherits the current
Settings > Destination directory when it is queued. New pipelines also have no explicit output
directory, so they inherit this value. A later destination change affects future jobs that still
inherit it, but not queued jobs or pipelines with an explicit directory. If neither directory is
set, outputs go into a stable pipeline-named subfolder beside the input.

CropDeck requests the `increment` policy from protocol programs. The runner plans final and side
outputs together, avoids input and output path collisions, and persists completed files without
clobbering an existing file. Re-running the same input chooses another stem. An empty save-snapshot
suffix resolves to `_snapshot`, so it cannot silently name the final image. Failure of a pipeline
does not remove or change the exported crop, its history entry, or the last-export target.

### Triggers, queue, and user interface

A successful export dispatches one job per pipeline with the After each export trigger, in list
order. Manual runs accept the last export or files chosen with a native dialog. A failed export
dispatches nothing. Each queued job snapshots its pipeline and resolved destination. The run queue
starts one process or model download at a time and shows running, waiting, and recent completed
jobs in the footer. It supports cancellation, removing a waiting job, pause and resume, and queue
clearing. Closing while work is pending asks whether to quit or keep running.

File > Pipelines follows Open recent. Configure is its first operation; the pipeline list follows
the separator, and Run on files is last. Ctrl+Shift+P opens Configure. Ctrl+P opens a centered
picker when no quick pipeline is armed. Up, Down, and Enter choose one. The top-right Play and Stop
font icons then appear beside the crop-glyph Capture control. Play or another Ctrl+P runs the
armed pipeline and briefly highlights Play. Stop clears only the quick selection; a running job
continues. The Copy crop action lives in File rather than the top bar.

Program discovery, validation, file dialogs, and process execution run on workers rather than in
an egui frame. CropDeck itself does not link the pipeline inference runtime or perform network
requests. The configured pipeline program may need network access for model downloads or an
external service.

## Verification already present

The existing automated suite covers catalog and parser agreement, protocol input and event
handling, output naming and collision prevention, fake-process queue ordering and cancellation,
config loading and round trips, shortcut migration, destination inheritance, picker navigation,
and font glyph availability. A fake-model test exercises the depth-plus-save sequence that exposed
the original input/output collision and empty-suffix failure. Build, test, formatting, Clippy, and
release-build checks passed for the integration commit. These checks are development validation,
not a decision to publish a release.

Those checks do not prove that native menus, modal sizing, keyboard focus, file dialogs, and a
real model run feel correct together. The real-model tests in `pipeline/tests/real_models.rs` are
ignored by default because they require downloaded models and test assets; transcription also
needs its configured local language-model service.

## Next work: pipeline usability

### 1. Verify the complete native workflow

Use an isolated application session or a deliberate manual session, not synthetic input against
the developer's shared desktop. Exercise first launch with no pipelines, creating a template,
editing and validating steps, setting and clearing an explicit output directory, changing
Settings > Destination, capturing a crop, automatic and manual runs, repeated runs, and the footer
queue controls. Confirm outputs and event order on disk as well as the visible result. Repeat the
depth-plus-save sequence using a real model when its assets are available.

Check the small-window layout, scroll reachability, native file pickers, menu placement, keyboard
focus, Ctrl+P picker navigation, Play's one-second feedback, and Stop while a job is running.
Record any failures as focused tests before fixing them. The
[native smoke procedure](development.md#native-smoke-procedure) documents safe window capture;
it must not take focus or send keystrokes to the shared desktop without an explicit opt-in.

### 2. Improve setup and recovery feedback

Test missing executable, unsupported protocol, invalid document, unavailable model, permission
errors, full destination, and a failing command program from the UI. Each state should say what
failed and offer the relevant next action without hiding the crop or clearing a valid pipeline.
Review whether the program status, model-download action, queue error, and output-reveal action
are discoverable at the point where users need them. This is a usability review, not a change to
the queue's sequential or no-overwrite rules.

### 3. Make configuration durable during long sessions

Pipeline edits currently persist only when CropDeck exits. Design an off-frame, atomic save path
for accepted configuration changes, with error reporting and coalescing so typing does not write
on every frame. Preserve the existing atomic replacement behavior, and test interruption and
write-failure recovery. This can be implemented independently of packaging or release work.

### 4. Choose and validate the next capability

Select new functionality from observed pipeline use rather than adding several model tasks at
once. The [pipeline roadmap](../pipeline/docs/roadmap.md) proposes object splitting, local tags,
matte refinement, metadata, and padding. Object splitting would require fan-out through later
steps, while metadata or padding are smaller changes. Any chosen task needs catalog/parser tests,
output-collision tests, a representative real-asset test, and an editor smoke run before it is
considered covered. The list is a set of candidates, not a decision to implement them all.

### 5. Keep the interaction code maintainable

The pipeline dialog and run queue modules now exceed the development guide's preferred module
size. When modifying either area, extract coherent responsibilities with tests instead of adding
more unrelated widget or process code to those files. Avoid a standalone refactor that changes no
user behavior unless it is needed to make the next feature safe to implement.

## Decisions retained for future changes

- The queue remains sequential and first in, first out. Pausing affects new starts, while explicit
  cancellation may stop a running child. The quick-run Stop icon is not a cancellation control.
- Protocol documents go through standard input and process arguments remain separate values.
  No pipeline command is assembled for a shell.
- Pipeline failures never invalidate a successful export. Protocol outputs must not silently
  overwrite existing files, and the final no-clobber write is the safety guard.
- The pipeline catalog, rather than hard-coded CropDeck forms, describes protocol task fields.
  Incompatible or unknown steps retain their stored data.
- Packaging and release are deferred. Revisit them only after the usability and capability work
  is sufficiently covered; they do not block development or testing with separately built tools.

## Release boundary, deferred

When pipeline behavior and usability are ready for a new application version, decide how to ship
both executables, verify model and runtime requirements on each target platform, run the native
smoke and optional real-model suites, update the version, and then publish the release. No release
or packaging change is part of the current pipeline-usability phase.
