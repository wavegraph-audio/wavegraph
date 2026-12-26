#ifndef WAVEGRAPH_DSP_H
#define WAVEGRAPH_DSP_H

/* Generated with cbindgen 0.29.4. Do not edit; see README.md. */

#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

/**
 * C ABI revision. Match this to WG_DSP_ABI_VERSION before using the library.
 */
#define WG_DSP_ABI_VERSION 1

/**
 * Maximum instructions in one prepared program.
 */
#define WG_DSP_MAX_OPS 256

/**
 * Maximum processors in a render call.
 */
#define WG_DSP_MAX_OBJECTS 256

/**
 * Maximum mono signal buses in a program.
 */
#define WG_DSP_MAX_BUSES 256

/**
 * Maximum total inlets or outlets on one C processor, including message ports.
 */
#define WG_DSP_MAX_PORTS 8

/**
 * Maximum total input events across all processors in a render call.
 */
#define WG_DSP_MAX_EVENTS 256

/**
 * A discrete-message inlet or outlet.
 */
#define WG_DSP_MESSAGE 0

/**
 * A mono signal inlet or outlet; signal inlets may also receive events.
 */
#define WG_DSP_SIGNAL 1

/**
 * Recoverable validation errors. No status contains an allocated error string.
 */
enum wg_dsp_status
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : int32_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  /**
   * The operation succeeded.
   */
  WG_DSP_STATUS_OK = 0,
  /**
   * A required pointer was null.
   */
  WG_DSP_STATUS_NULL = 1,
  /**
   * A pointer did not meet its required alignment.
   */
  WG_DSP_STATUS_ALIGNMENT = 2,
  /**
   * A length overflowed or could not describe a Rust slice.
   */
  WG_DSP_STATUS_LENGTH = 3,
  /**
   * A fixed ABI capacity was exceeded.
   */
  WG_DSP_STATUS_CAPACITY = 4,
  /**
   * Missing or unsupported bytecode version.
   */
  WG_DSP_STATUS_VERSION = 5,
  /**
   * Truncated or unknown instruction.
   */
  WG_DSP_STATUS_INSTRUCTION = 6,
  /**
   * A source bus has not yet been produced.
   */
  WG_DSP_STATUS_BUS = 7,
  /**
   * Missing processor or duplicate call to a processor.
   */
  WG_DSP_STATUS_OBJECT = 8,
  /**
   * Invalid port kind, missing callback, or incompatible processor layout.
   */
  WG_DSP_STATUS_PORTS = 9,
  /**
   * Insufficient program storage or sample buffers.
   */
  WG_DSP_STATUS_BUFFERS = 10,
  /**
   * Invalid event destination, frame offset, or order.
   */
  WG_DSP_STATUS_EVENT = 11,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum wg_dsp_status wg_dsp_status;
#else
typedef int32_t wg_dsp_status;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

/**
 * Opaque prepared program and reusable scratch, placed in caller-owned storage.
 * Its bytecode is borrowed immutably until deinit. Handles must not be copied
 * or moved, and access to a handle must be serialized, including from callbacks.
 */
typedef struct WgDspProgram WgDspProgram;

/**
 * A frame-offset message. WaveGraph transports `message` without dereferencing
 * it. The application defines its representation; null is permitted.
 */
typedef struct WgDspEvent {
  /**
   * Zero-based frame offset. For zero-frame calls, only zero is accepted.
   */
  size_t frame;
  /**
   * Local inlet on delivery or local message outlet on emission.
   */
  size_t port;
  /**
   * Application-defined borrowed payload.
   */
  const void *message;
} WgDspEvent;

/**
 * Emit one event from a processor. Returns 1 if accepted, 0 if rejected.
 * The context, event and payload are borrowed only for this synchronous call.
 * Calls on the same context must not overlap or recurse, including from a sink.
 */
typedef uint8_t (*WgDspEmit)(void *context, const struct WgDspEvent *event);

/**
 * Borrowed view passed to a C processor for one synchronous callback.
 * No pointer in this view may be retained after the callback returns.
 */
typedef struct WgDspContext {
  /**
   * Number of samples in each input and output plane.
   */
  size_t frames;
  /**
   * One read-only plane per signal inlet, in inlet order.
   */
  const float *const *inputs;
  /**
   * Number of input planes.
   */
  size_t input_count;
  /**
   * One writable plane per signal outlet, in outlet order. Fully overwrite
   * each output; never write through an input pointer.
   */
  float *const *outputs;
  /**
   * Number of output planes.
   */
  size_t output_count;
  /**
   * Validated events for this processor. Payloads belong to the application.
   */
  const struct WgDspEvent *events;
  /**
   * Number of events.
   */
  size_t event_count;
  /**
   * Synchronous event emitter, always non-null in a processor callback.
   */
  WgDspEmit emit;
  /**
   * Pass this opaque value unchanged to `emit`.
   */
  void *emit_context;
} WgDspContext;

/**
 * Process one block. Do not throw exceptions, longjmp, unwind, retain the
 * context, or reenter rendering with state or storage borrowed by this call.
 */
typedef void (*WgDspProcess)(void *user, const struct WgDspContext *context);

/**
 * Application-owned state and fixed port layout for one graph object.
 */
typedef struct WgDspProcessor {
  /**
   * Passed unchanged to `process`; may be null if the callback permits it.
   */
  void *user;
  /**
   * WG_DSP_MESSAGE or WG_DSP_SIGNAL for each inlet; null if empty.
   */
  const uint8_t *inlets;
  /**
   * Total inlets, at most WG_DSP_MAX_PORTS.
   */
  size_t inlet_count;
  /**
   * WG_DSP_MESSAGE or WG_DSP_SIGNAL for each outlet; null if empty.
   */
  const uint8_t *outlets;
  /**
   * Total outlets, at most WG_DSP_MAX_PORTS.
   */
  size_t outlet_count;
  /**
   * Required callback. The caller owns and eventually destroys `user`.
   */
  WgDspProcess process;
} WgDspProcessor;

/**
 * A processor's input events in nondecreasing frame order; ties retain order.
 */
typedef struct WgDspEvents {
  /**
   * Event array, or null when `len` is zero.
   */
  const struct WgDspEvent *data;
  /**
   * Number of events.
   */
  size_t len;
} WgDspEvents;

/**
 * Host event sink. Returns 1 if accepted, 0 if rejected. It must copy any event
 * it keeps, and arrange a longer payload lifetime itself if needed.
 * A sink must not call back into the active processor's emitter or program.
 */
typedef uint8_t (*WgDspSink)(void *context, uint8_t object, const struct WgDspEvent *event);

/**
 * Arguments borrowed for one render call. This structure and all its metadata
 * remain immutable until rendering returns; only sample planes and processor
 * state may be changed by callbacks.
 */
typedef struct WgDspRender {
  /**
   * Processor table indexed by bytecode object ID.
   */
  const struct WgDspProcessor *processors;
  /**
   * Table length, at most WG_DSP_MAX_OBJECTS.
   */
  size_t processor_count;
  /**
   * Contiguous, initialized planar samples: bus i starts at i * frames.
   * Required planes are exclusively borrowed; null is allowed if no samples
   * are needed. Extra samples are ignored and left unchanged.
   */
  float *samples;
  /**
   * Available samples, not bytes. Must be at least program_buses * frames.
   */
  size_t sample_count;
  /**
   * Runtime block length. Zero delivers offset-zero events without audio.
   */
  size_t frames;
  /**
   * Per-object event lists. Omitted trailing lists are empty.
   */
  const struct WgDspEvents *events;
  /**
   * Number of lists, no greater than processor_count. Null is allowed at zero.
   */
  size_t event_list_count;
  /**
   * Optional host sink. With no sink, the processor's emitter returns zero.
   */
  WgDspSink sink;
  /**
   * Passed unchanged to `sink`; may be null if the sink permits it.
   */
  void *sink_context;
} WgDspRender;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

/**
 * Return the loaded library's C ABI revision.
 */
uint32_t wg_dsp_abi_version(void);

/**
 * Required bytes of caller-owned storage. Query the loaded library; the size
 * is target-dependent and is not part of the stable C structure layout.
 */
size_t wg_dsp_program_size(void);

/**
 * Required alignment of caller-owned program storage.
 */
size_t wg_dsp_program_align(void);

/**
 * Decode bytecode into caller-owned aligned storage, outside the audio callback.
 * On success, write the handle to `output`. On validation failure, write null
 * to a valid `output` and leave storage unchanged. No heap allocation occurs.
 *
 * # Safety
 * `output` must be writable for one pointer. `storage` must be writable for
 * `storage_len` bytes, aligned as queried, and not contain a live handle.
 * `code` must be readable for `code_len` initialized bytes and remain alive
 * and unchanged until deinit. These three memory regions must be disjoint.
 * Storage and bytecode must not be accessed incompatibly during the handle's
 * lifetime. Null and misaligned pointers are rejected before dereferencing.
 */
wg_dsp_status wg_dsp_program_init(void *storage,
                                  size_t storage_len,
                                  const uint8_t *code,
                                  size_t code_len,
                                  struct WgDspProgram **output);

/**
 * End the bytecode borrow and destroy the handle without freeing its storage.
 * Null is a successful no-op. The caller may free or reinitialize storage after
 * success; no subsequent call may use the old handle.
 *
 * # Safety
 * A non-null pointer must refer to one live handle returned by init, with
 * exclusive access. Do not deinit twice or from within a callback on the handle.
 */
wg_dsp_status wg_dsp_program_deinit(struct WgDspProgram *program);

/**
 * Write the required number of mono buses to `output`.
 *
 * # Safety
 * `program` must be a live handle, and `output` must be writable and disjoint
 * from the handle and its bytecode. Serialize this call with all handle access.
 */
wg_dsp_status wg_dsp_program_buses(const struct WgDspProgram *program, size_t *output);

/**
 * Render f32 audio through the prepared graph. Gains and mixes preserve
 * headroom, so processor inputs can exceed [-1, 1]. After the last reader,
 * the VM clips gain and mix results to [-1, 1] for the host. Native
 * processor outputs retain the amplitudes written by the callback.
 *
 * The wrapper uses no allocation, locks, logging, or background work.
 * All input validation finishes before a processor or sink call or sample
 * write. On validation failure, samples and processor state are unchanged.
 * Internal scratch may change. Processor and sink work must meet the
 * application's audio deadline.
 *
 * # Safety
 * `program` must be a live, exclusively accessible handle. `render`, its
 * tables, port arrays and event arrays must be readable, initialized and
 * immutable for this call. The required sample region must be initialized,
 * writable and disjoint from all metadata, bytecode, handle storage, and
 * processor/sink state. Processor/sink state must satisfy its callback's
 * contract and cannot alias any Rust borrow. Payloads must remain valid for
 * callbacks that use them. No other thread or callback may access the handle,
 * mutate input metadata or access the required sample region during rendering,
 * except through the callback's supplied plane pointers. Callbacks must return
 * normally and not retain borrowed pointers. Null with zero length is allowed.
 */
wg_dsp_status wg_dsp_render_f32(struct WgDspProgram *program, const struct WgDspRender *render);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* WAVEGRAPH_DSP_H */
