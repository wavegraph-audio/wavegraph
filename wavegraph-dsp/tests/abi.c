/* Exercise the generated header and actual Rust ABI from a strict C11 caller. */
#include "wavegraph_dsp.h"
#include <stdio.h>
#include <string.h>

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #condition); \
        exit(EXIT_FAILURE); \
    } \
} while (0)

static const uint8_t CODE[] = {1, 1, 0, 0, 1, 2, 0, 64, 3, 0, 1};
static const uint8_t INLETS[] = {WG_DSP_MESSAGE};
static const uint8_t OUTLETS[] = {WG_DSP_SIGNAL, WG_DSP_MESSAGE};

typedef struct {
    size_t calls;
    float level;
    size_t emitted_count;
    uint8_t emitted[8];
    int probe_emission;
} State;

typedef struct {
    size_t count;
    uint8_t accept;
    uint8_t objects[8];
    WgDspEvent events[8];
} Capture;

static uint8_t capture(void *user, uint8_t object, const WgDspEvent *event)
{
    Capture *sink = user;
    CHECK(sink->count < 8);
    sink->objects[sink->count] = object;
    sink->events[sink->count++] = *event;
    return sink->accept;
}

static void emit(State *state, const WgDspContext *context, const WgDspEvent *event)
{
    CHECK(state->emitted_count < 8);
    state->emitted[state->emitted_count++] = context->emit(context->emit_context, event);
}

static void process(void *user, const WgDspContext *context)
{
    State *state = user;
    ++state->calls;
    state->emitted_count = 0;
    CHECK(context->input_count == 0 && context->output_count == 1);
    size_t next = 0;
    for (size_t frame = 0;; ++frame) {
        while (next < context->event_count && context->events[next].frame == frame) {
            WgDspEvent event = context->events[next++];
            if (event.message != NULL) {
                state->level = *(const float *)event.message;
            }
            event.port = 1;
            emit(state, context, &event);
        }
        if (frame == context->frames) {
            break;
        }
        context->outputs[0][frame] = state->level;
    }
    if (state->probe_emission) {
        WgDspEvent event = {.frame = 2, .port = 1, .message = NULL};
        emit(state, context, &event); /* Accepted. */
        event.frame = 1;
        emit(state, context, &event); /* Earlier than an accepted event. */
        event.frame = 2;
        event.port = 0;
        emit(state, context, &event); /* A signal outlet. */
        event.port = 1;
        event.frame = context->frames;
        emit(state, context, &event); /* Belongs to the next block. */
        emit(state, context, NULL);
        event.frame = 2;
        emit(state, context, &event); /* A tie retains its order. */
    }
}

static void copy_signal(void *user, const WgDspContext *context)
{
    State *state = user;
    ++state->calls;
    CHECK(context->input_count == 1 && context->output_count == 1);
    CHECK(context->event_count == 0);
    for (size_t frame = 0; frame < context->frames; ++frame) {
        context->outputs[0][frame] = context->inputs[0][frame];
    }
}

typedef struct {
    void *storage;
    WgDspProgram *program;
    State states[2];
    WgDspProcessor processors[2];
    float samples[16];
    Capture capture;
    WgDspRender render;
} Session;

static void init(Session *session)
{
    *session = (Session){0};
    const size_t size = wg_dsp_program_size();
    session->storage = aligned_alloc(wg_dsp_program_align(), size);
    CHECK(session->storage != NULL);
    CHECK(wg_dsp_program_init(session->storage, size, CODE, sizeof(CODE),
                              &session->program) == WG_DSP_STATUS_OK);
    for (size_t i = 0; i < 2; ++i) {
        session->processors[i] = (WgDspProcessor){
            .user = &session->states[i],
            .inlets = INLETS, .inlet_count = 1,
            .outlets = OUTLETS, .outlet_count = 2,
            .process = process
        };
    }
    for (size_t i = 0; i < 16; ++i) {
        session->samples[i] = 9.0f;
    }
    session->capture.accept = 1;
    session->render = (WgDspRender){
        .processors = session->processors, .processor_count = 2,
        .samples = session->samples, .sample_count = 16, .frames = 4,
        .sink = capture, .sink_context = &session->capture
    };
}

static void rejected(Session *session, const WgDspRender *render, wg_dsp_status expected)
{
    /* Every failed call must leave the C caller's entire state unchanged. */
    State states[2];
    Capture sink;
    float samples[16];
    memcpy(states, session->states, sizeof(states));
    memcpy(&sink, &session->capture, sizeof(sink));
    memcpy(samples, session->samples, sizeof(samples));
    CHECK(wg_dsp_render_f32(session->program, render) == expected);
    CHECK(memcmp(states, session->states, sizeof(states)) == 0);
    CHECK(memcmp(&sink, &session->capture, sizeof(sink)) == 0);
    CHECK(memcmp(samples, session->samples, sizeof(samples)) == 0);
}

static void program_validation(void)
{
    const size_t size = wg_dsp_program_size();
    const size_t alignment = wg_dsp_program_align();
    unsigned char *storage = aligned_alloc(alignment, size + alignment);
    CHECK(storage != NULL && alignment > 1 && size % alignment == 0);
    memset(storage, 0xa5, size);
    WgDspProgram *program;
    CHECK(wg_dsp_program_init(NULL, size, CODE, sizeof(CODE), &program) == WG_DSP_STATUS_NULL);
    CHECK(program == NULL);
    CHECK(wg_dsp_program_init(storage + 1, size, CODE, sizeof(CODE), &program) == WG_DSP_STATUS_ALIGNMENT);
    CHECK(wg_dsp_program_init(storage, size - 1, CODE, sizeof(CODE), &program) == WG_DSP_STATUS_BUFFERS);
    CHECK(wg_dsp_program_init(storage, size, CODE, sizeof(CODE), NULL) == WG_DSP_STATUS_NULL);
    CHECK(wg_dsp_program_init(storage, size, NULL, 1, &program) == WG_DSP_STATUS_NULL);
    CHECK(wg_dsp_program_init(storage, size, NULL, 0, &program) == WG_DSP_STATUS_VERSION);
    CHECK(wg_dsp_program_init(storage, size, CODE, SIZE_MAX, &program) == WG_DSP_STATUS_LENGTH);
    static const struct {
        uint8_t code[9];
        size_t len;
        wg_dsp_status status;
    } invalid[] = {
        {{2}, 1, WG_DSP_STATUS_VERSION},
        {{1, 99}, 2, WG_DSP_STATUS_INSTRUCTION},
        {{1, 1}, 2, WG_DSP_STATUS_INSTRUCTION},
        {{1, 2, 0, 128}, 4, WG_DSP_STATUS_BUS},
        {{1, 1, 0, 0, 1, 1, 0, 0, 1}, 9, WG_DSP_STATUS_OBJECT},
        {{1, 1, 0, 0, 9}, 5, WG_DSP_STATUS_CAPACITY}
    };
    for (size_t i = 0; i < sizeof(invalid) / sizeof(invalid[0]); ++i) {
        CHECK(wg_dsp_program_init(storage, size, invalid[i].code, invalid[i].len,
                                  &program) == invalid[i].status);
        CHECK(program == NULL);
    }
    for (size_t i = 0; i < size; ++i) {
        CHECK(storage[i] == 0xa5);
    }
    free(storage);
}

static void render_validation(Session *session)
{
    WgDspRender render = session->render;
    rejected(session, NULL, WG_DSP_STATUS_NULL);
    CHECK(wg_dsp_render_f32(NULL, &render) == WG_DSP_STATUS_NULL);
    render.processor_count = WG_DSP_MAX_OBJECTS + 1;
    rejected(session, &render, WG_DSP_STATUS_CAPACITY);
    render = session->render;
    render.processors = NULL;
    rejected(session, &render, WG_DSP_STATUS_NULL);
    render.processor_count = 0;
    rejected(session, &render, WG_DSP_STATUS_OBJECT);
    render = session->render;
    render.sample_count = 11;
    rejected(session, &render, WG_DSP_STATUS_BUFFERS);
    render.sample_count = SIZE_MAX;
    render.frames = SIZE_MAX;
    rejected(session, &render, WG_DSP_STATUS_LENGTH);
    render.frames = (size_t)PTRDIFF_MAX / sizeof(float) + 1;
    rejected(session, &render, WG_DSP_STATUS_LENGTH);
    render = session->render;
    render.samples = NULL;
    rejected(session, &render, WG_DSP_STATUS_NULL);
    render.samples = (float *)((unsigned char *)session->samples + 1);
    rejected(session, &render, WG_DSP_STATUS_ALIGNMENT);

    WgDspProcessor processor = session->processors[0];
    render = session->render;
    render.processors = &processor;
    render.processor_count = 1;
    processor.process = NULL;
    rejected(session, &render, WG_DSP_STATUS_PORTS);
    processor = session->processors[0];
    const uint8_t invalid_port = 2;
    processor.inlets = &invalid_port;
    rejected(session, &render, WG_DSP_STATUS_PORTS);
    processor = session->processors[0];
    processor.inlet_count = WG_DSP_MAX_PORTS + 1;
    rejected(session, &render, WG_DSP_STATUS_CAPACITY);
    processor = session->processors[0];
    processor.outlets = OUTLETS + 1;
    processor.outlet_count = 1;
    rejected(session, &render, WG_DSP_STATUS_PORTS);

    WgDspEvent events[2] = {{.frame = 4}, {.frame = 0}};
    WgDspEvents lists[2] = {{.data = events, .len = 1}, {0}};
    render = session->render;
    render.events = lists;
    render.event_list_count = 1;
    rejected(session, &render, WG_DSP_STATUS_EVENT);
    events[0] = (WgDspEvent){.port = 1};
    rejected(session, &render, WG_DSP_STATUS_EVENT);
    events[0] = (WgDspEvent){.frame = 1};
    lists[0].len = 2;
    rejected(session, &render, WG_DSP_STATUS_EVENT);
    lists[0].len = WG_DSP_MAX_EVENTS + 1;
    rejected(session, &render, WG_DSP_STATUS_CAPACITY);
    lists[0] = (WgDspEvents){.len = 1};
    rejected(session, &render, WG_DSP_STATUS_NULL);
    lists[0].data = (const WgDspEvent *)((const unsigned char *)events + 1);
    rejected(session, &render, WG_DSP_STATUS_ALIGNMENT);
    lists[0] = (WgDspEvents){0};
    lists[1] = (WgDspEvents){.data = events, .len = 1};
    render.event_list_count = 2;
    rejected(session, &render, WG_DSP_STATUS_EVENT); /* Inactive processor 1. */
    render.event_list_count = 3;
    rejected(session, &render, WG_DSP_STATUS_EVENT);
    render.event_list_count = 1;
    render.events = NULL;
    rejected(session, &render, WG_DSP_STATUS_NULL);
}

static void rendering_and_events(Session *session)
{
    const float negative = -0.75f, positive = 0.75f;
    const WgDspEvent events[] = {
        {.frame = 0, .message = &negative},
        {.frame = 2, .message = &positive},
        {.frame = 2, .message = NULL}
    };
    WgDspEvents list = {.data = events, .len = 3};
    WgDspRender render = session->render;
    render.events = &list;
    render.event_list_count = 1;
    CHECK(wg_dsp_render_f32(session->program, &render) == WG_DSP_STATUS_OK);
    CHECK(session->states[0].calls == 1 && session->states[1].calls == 0);
    CHECK(session->capture.count == 3);
    for (size_t i = 0; i < 3; ++i) {
        CHECK(session->capture.objects[i] == 0);
        CHECK(session->capture.events[i].port == 1);
        CHECK(session->capture.events[i].frame == events[i].frame);
        CHECK(session->capture.events[i].message == events[i].message);
        CHECK(session->states[0].emitted[i] == 1);
    }
    for (size_t i = 0; i < 4; ++i) {
        CHECK(session->samples[i] == (i < 2 ? negative : positive));
        CHECK(session->samples[4 + i] == (i < 2 ? negative : positive) * 0.5f);
        CHECK(session->samples[8 + i] == (i < 2 ? -1.0f : 1.0f));
        CHECK(session->samples[12 + i] == 9.0f);
    }

    session->capture.count = 0;
    session->states[0].probe_emission = 1;
    CHECK(wg_dsp_render_f32(session->program, &session->render) == WG_DSP_STATUS_OK);
    static const uint8_t accepted[] = {1, 0, 0, 0, 0, 1};
    CHECK(session->states[0].emitted_count == sizeof(accepted));
    CHECK(memcmp(session->states[0].emitted, accepted, sizeof(accepted)) == 0);
    CHECK(session->capture.count == 2);
    CHECK(session->capture.events[0].frame == 2 && session->capture.events[1].frame == 2);
    session->states[0].probe_emission = 0;

    session->capture.count = 0;
    session->capture.accept = 0;
    list.len = 1;
    CHECK(wg_dsp_render_f32(session->program, &render) == WG_DSP_STATUS_OK);
    CHECK(session->capture.count == 1 && session->states[0].emitted[0] == 0);
    session->capture.count = 0;
    render.sink = NULL;
    render.samples = NULL;
    render.sample_count = 0;
    render.frames = 0;
    CHECK(wg_dsp_render_f32(session->program, &render) == WG_DSP_STATUS_OK);
    CHECK(session->states[0].level == negative);
    CHECK(session->states[0].emitted[0] == 0 && session->capture.count == 0);
}

int main(void)
{
    CHECK(wg_dsp_abi_version() == WG_DSP_ABI_VERSION);
    CHECK(sizeof(wg_dsp_status) == sizeof(int32_t));
    CHECK(wg_dsp_program_deinit(NULL) == WG_DSP_STATUS_OK);
    program_validation();
    Session session;
    init(&session);
    size_t buses;
    CHECK(wg_dsp_program_buses(session.program, &buses) == WG_DSP_STATUS_OK && buses == 3);
    CHECK(wg_dsp_program_buses(session.program, NULL) == WG_DSP_STATUS_NULL);
    CHECK(wg_dsp_program_buses(NULL, &buses) == WG_DSP_STATUS_NULL);
    render_validation(&session);
    rendering_and_events(&session);
    CHECK(wg_dsp_program_deinit(session.program) == WG_DSP_STATUS_OK);

    /* Message ports do not consume entries in the signal-plane pointer tables. */
    static const uint8_t routed[] = {1, 1, 0, 0, 1, 1, 1, 1, 1, 0};
    static const uint8_t mixed_ports[] = {WG_DSP_MESSAGE, WG_DSP_SIGNAL};
    CHECK(wg_dsp_program_init(session.storage, wg_dsp_program_size(), routed, sizeof(routed),
                              &session.program) == WG_DSP_STATUS_OK);
    session.processors[1].inlets = mixed_ports;
    session.processors[1].inlet_count = 2;
    session.processors[1].outlets = mixed_ports;
    session.processors[1].process = copy_signal;
    CHECK(wg_dsp_render_f32(session.program, &session.render) == WG_DSP_STATUS_OK);
    CHECK(session.states[1].calls == 1);
    CHECK(memcmp(session.samples, session.samples + 4, 4 * sizeof(float)) == 0);
    CHECK(wg_dsp_program_deinit(session.program) == WG_DSP_STATUS_OK);

    /* Double a signal, copy it through the C processor, then halve the copy.
     * Both the callback and the trim must receive +/-1.5 on their inputs.
     * Clipping on either side of the callback would leave only +/-0.5.
     * The host sees the clipped mix and the unmodified callback output. */
    static const uint8_t headroom[] = {
        1,
        1, 0, 0, 1,    /* source -> bus 0 */
        3, 0, 0,       /* mix -> bus 1 */
        1, 1, 1, 1, 1, /* copy_signal -> bus 2 */
        2, 2, 64       /* half gain -> bus 3 */
    };
    CHECK(wg_dsp_program_init(session.storage, wg_dsp_program_size(), headroom, sizeof(headroom),
                              &session.program) == WG_DSP_STATUS_OK);
    for (int sign = -1; sign <= 1; sign += 2) {
        const float source = sign * 0.75f;
        session.states[0].level = source;
        CHECK(wg_dsp_render_f32(session.program, &session.render) == WG_DSP_STATUS_OK);
        for (size_t i = 0; i < 4; ++i) {
            CHECK(session.samples[i] == source);
            CHECK(session.samples[4 + i] == sign);
            CHECK(session.samples[8 + i] == 2.0f * source);
            CHECK(session.samples[12 + i] == source);
        }
    }
    CHECK(wg_dsp_program_deinit(session.program) == WG_DSP_STATUS_OK);

    /* Storage can be reused; an empty graph accepts null, zero-length tables. */
    static const uint8_t empty[] = {1};
    CHECK(wg_dsp_program_init(session.storage, wg_dsp_program_size(), empty, sizeof(empty),
                              &session.program) == WG_DSP_STATUS_OK);
    const WgDspRender render = {0};
    CHECK(wg_dsp_render_f32(session.program, &render) == WG_DSP_STATUS_OK);
    CHECK(wg_dsp_program_deinit(session.program) == WG_DSP_STATUS_OK);
    free(session.storage);
    puts("C ABI integration tests passed");
    return EXIT_SUCCESS;
}
