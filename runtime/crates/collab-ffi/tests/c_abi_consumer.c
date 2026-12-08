#include "../include/arcanine_ffi.h"

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Parses 64 lowercase hex digits into 32 bytes. Returns 0 on any other input. */
static int parse_hex32(const char *hex, uint8_t out[32]) {
    size_t index;
    if (hex == NULL || strlen(hex) != 64u) {
        return 0;
    }
    for (index = 0; index < 32u; index++) {
        unsigned int byte = 0u;
        if (sscanf(hex + 2u * index, "%2x", &byte) != 1) {
            return 0;
        }
        out[index] = (uint8_t)byte;
    }
    return 1;
}

/* Parses lowercase hex of any even length into `out` (capacity `cap`). Returns 0 on any other input. */
static int parse_hex_bytes(const char *hex, uint8_t *out, size_t cap, size_t *out_len) {
    size_t length;
    size_t index;
    if (hex == NULL) {
        return 0;
    }
    length = strlen(hex);
    if (length % 2u != 0u || length / 2u > cap) {
        return 0;
    }
    for (index = 0; index < length / 2u; index++) {
        unsigned int byte = 0u;
        if (sscanf(hex + 2u * index, "%2x", &byte) != 1) {
            return 0;
        }
        out[index] = (uint8_t)byte;
    }
    *out_len = length / 2u;
    return 1;
}

#define CHECK(cond, msg)                                                       \
    do {                                                                       \
        if (!(cond)) {                                                         \
            fprintf(stderr, "FAIL (%s:%d): %s\n", __FILE__, __LINE__, (msg));  \
            return 1;                                                          \
        }                                                                      \
    } while (0)

static ArcaId16 make_id(uint8_t fill) {
    ArcaId16 id;
    memset(id.bytes, (int)fill, sizeof(id.bytes));
    return id;
}

typedef struct {
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    unsigned int total;
    unsigned int arrived;
} ReaderBarrier;

static void reader_barrier_init(ReaderBarrier *b, unsigned int total) {
    pthread_mutex_init(&b->mutex, NULL);
    pthread_cond_init(&b->cond, NULL);
    b->total = total;
    b->arrived = 0u;
}

static void reader_barrier_destroy(ReaderBarrier *b) {
    pthread_cond_destroy(&b->cond);
    pthread_mutex_destroy(&b->mutex);
}

static void reader_barrier_wait(ReaderBarrier *b) {
    pthread_mutex_lock(&b->mutex);
    b->arrived += 1u;
    if (b->arrived >= b->total) {
        pthread_cond_broadcast(&b->cond);
    } else {
        while (b->arrived < b->total) {
            pthread_cond_wait(&b->cond, &b->mutex);
        }
    }
    pthread_mutex_unlock(&b->mutex);
}

typedef struct {
    const ArcaRuntime *runtime;
    ArcaId16 text_id;
    ArcaHash32 expected_hash;
    ReaderBarrier *barrier;
    int failed;
} ConcurrentReaderCtx;

static void *concurrent_reader_worker(void *arg) {
    ConcurrentReaderCtx *ctx = (ConcurrentReaderCtx *)arg;
    static const uint8_t root_texts_query[2] = {0x81u, 0x06u};
    int iter;
    reader_barrier_wait(ctx->barrier);
    for (iter = 0; iter < 32; ++iter) {
        ArcaSnapshotArtifact snap;
        ArcaByteBuffer view;
        ArcaByteBuffer vis;
        ArcaHash32 hash;
        memset(&snap, 0, sizeof(snap));
        memset(&view, 0, sizeof(view));
        memset(&vis, 0, sizeof(vis));
        memset(&hash, 0, sizeof(hash));
        if (arca_runtime_snapshot(ctx->runtime, &snap) != ARCA_STATUS_OK ||
            memcmp(snap.kernel_state_hash.bytes, ctx->expected_hash.bytes, 32u) != 0) {
            arca_snapshot_artifact_free(&snap);
            ctx->failed = 1;
            return NULL;
        }
        arca_snapshot_artifact_free(&snap);

        if (arca_runtime_read(ctx->runtime, root_texts_query, 2u, &view) != ARCA_STATUS_OK ||
            view.len == 0u) {
            arca_buffer_free(&view);
            ctx->failed = 1;
            return NULL;
        }
        arca_buffer_free(&view);

        if (arca_runtime_visible_text(ctx->runtime, ctx->text_id, &vis) != ARCA_STATUS_OK ||
            vis.len != 2u || memcmp(vis.ptr, "hi", 2u) != 0) {
            arca_buffer_free(&vis);
            ctx->failed = 1;
            return NULL;
        }
        arca_buffer_free(&vis);

        if (arca_runtime_state_hash(ctx->runtime, &hash) != ARCA_STATUS_OK ||
            memcmp(hash.bytes, ctx->expected_hash.bytes, 32u) != 0) {
            ctx->failed = 1;
            return NULL;
        }
    }
    return NULL;
}

/* RM4.5 R3 (J8, patch-list version 1): the runtime derives the identity of a created dataset,
 * view, or comment thread from the creating operation (ADR-0022 decision 2.1), so a host reads it
 * back from the patch list of the commit. The list is a canonical CBOR array of patches, and
 * every patch is [kind, payload] (ADR-0022 decision 9). The first patch of the list is read: it is
 * the byte sequence 0x82 <kind> <payload array header> 0x50 followed by the 16 identity bytes.
 * `patch_count` is the number of patches that the commit must report. */
static int created_identity(
    const ArcaCommitResult *commit,
    uint8_t patch_count,
    uint8_t patch_kind,
    uint8_t payload_header,
    ArcaId16 *out
) {
    const uint8_t *cbor = commit->patch_list_cbor.ptr;
    if (cbor == NULL || commit->patch_list_cbor.len < 21u) {
        return 0;
    }
    if (cbor[0] != (uint8_t)(0x80u | patch_count) || cbor[1] != 0x82u || cbor[2] != patch_kind ||
        cbor[3] != payload_header || cbor[4] != 0x50u) {
        return 0;
    }
    memcpy(out->bytes, cbor + 5u, sizeof(out->bytes));
    return 1;
}

/* A canonical CBOR writer for the host commands of the component surface (RM4.5 R5). The
 * component commands are generic host commands (ADR-0022 decision 5): the host builds them, names
 * a definition by the hash that arca_runtime_registry_keys reports, and reads the created
 * identities from the commit result. Only heads below 65536 are needed here. */
typedef struct {
    uint8_t bytes[1024];
    size_t len;
} CborBuf;

static void cb_head(CborBuf *buffer, uint8_t major, uint64_t value) {
    uint8_t prefix = (uint8_t)(major << 5);
    if (value < 24u) {
        buffer->bytes[buffer->len++] = (uint8_t)(prefix | (uint8_t)value);
    } else if (value <= 0xffu) {
        buffer->bytes[buffer->len++] = (uint8_t)(prefix | 24u);
        buffer->bytes[buffer->len++] = (uint8_t)value;
    } else {
        buffer->bytes[buffer->len++] = (uint8_t)(prefix | 25u);
        buffer->bytes[buffer->len++] = (uint8_t)(value >> 8);
        buffer->bytes[buffer->len++] = (uint8_t)(value & 0xffu);
    }
}

static void cb_text(CborBuf *buffer, const char *text) {
    size_t length = strlen(text);
    cb_head(buffer, 3u, (uint64_t)length);
    memcpy(buffer->bytes + buffer->len, text, length);
    buffer->len += length;
}

static void cb_bytes(CborBuf *buffer, const uint8_t *data, size_t length) {
    cb_head(buffer, 2u, (uint64_t)length);
    memcpy(buffer->bytes + buffer->len, data, length);
    buffer->len += length;
}

/* Finds the hash of `type_id`@1 in a canonical registry-keys list: a definite array of
 * [hash (32 bytes), type_id (text under 256 bytes), schema_version (unsigned under 24)]. */
static int find_definition_hash(const ArcaByteBuffer *keys, const char *type_id, uint8_t hash[32]) {
    const uint8_t *data = keys->ptr;
    size_t at = 0u;
    size_t count = 0u;
    size_t index;
    if (data == NULL || keys->len < 1u || (data[0] & 0xe0u) != 0x80u) {
        return 0;
    }
    if ((data[0] & 0x1fu) < 24u) {
        count = (size_t)(data[0] & 0x1fu);
        at = 1u;
    } else if ((data[0] & 0x1fu) == 24u && keys->len > 1u) {
        count = (size_t)data[1];
        at = 2u;
    } else {
        return 0;
    }
    for (index = 0u; index < count; index++) {
        const uint8_t *entry_hash;
        size_t type_len;
        if (at + 36u > keys->len || data[at] != 0x83u || data[at + 1u] != 0x58u ||
            data[at + 2u] != 0x20u) {
            return 0;
        }
        entry_hash = data + at + 3u;
        at += 35u;
        if ((data[at] & 0xe0u) != 0x60u) {
            return 0;
        }
        if ((data[at] & 0x1fu) < 24u) {
            type_len = (size_t)(data[at] & 0x1fu);
            at += 1u;
        } else if ((data[at] & 0x1fu) == 24u && at + 1u < keys->len) {
            type_len = (size_t)data[at + 1u];
            at += 2u;
        } else {
            return 0;
        }
        if (at + type_len + 1u > keys->len) {
            return 0;
        }
        if (type_len == strlen(type_id) && memcmp(data + at, type_id, type_len) == 0 &&
            data[at + type_len] == 1u) {
            memcpy(hash, entry_hash, 32u);
            return 1;
        }
        at += type_len + 1u;
    }
    return 0;
}

/* The identity of the n-th entry of a created-identities list that has the given kind: entries
 * are 0x82 <kind> 0x50 <16 bytes>, after the array head. Returns 0 when there is no such entry. */
static int created_entry(const ArcaByteBuffer *created, size_t entry, uint8_t kind, ArcaId16 *out) {
    size_t at = 1u + entry * 19u;
    if (created->ptr == NULL || (created->ptr[0] & 0xe0u) != 0x80u || at + 19u > created->len) {
        return 0;
    }
    if (created->ptr[at] != 0x82u || created->ptr[at + 1u] != kind || created->ptr[at + 2u] != 0x50u) {
        return 0;
    }
    memcpy(out->bytes, created->ptr + at + 3u, 16u);
    return 1;
}

/* RT1 (ADR-0022 decision 2.3): a text exists only after the host command CreateRootText committed
 * it. The command is the grammar tag 15 with an empty payload (bytes 82 0f 80); the runtime derives
 * the identity of the text from the creating operation and reports it as created identity kind 3,
 * so the host reads the identity from the commit result and never chooses one. Returns 1 when the
 * commit succeeded and reported exactly one root text. A non-NULL `out_commit` keeps the commit
 * result for the caller, who frees it. */
static int create_root_text(ArcaRuntime *runtime, ArcaId16 *out_text, ArcaCommitResult *out_commit) {
    static const uint8_t command[] = {0x82u, 0x0fu, 0x80u};
    ArcaCommitResult commit;
    int ok;
    memset(&commit, 0, sizeof(commit));
    if (arca_runtime_transact_host_command(
            runtime, 1u, command, (uint64_t)sizeof(command), &commit
        ) != ARCA_STATUS_OK) {
        return 0;
    }
    ok = commit.created_cbor.len == 20u && created_entry(&commit.created_cbor, 0u, 3u, out_text);
    if (out_commit != NULL) {
        *out_commit = commit;
    } else {
        arca_commit_result_free(&commit);
    }
    return ok;
}

/* One change that creates a root text and writes `text` into it at index 0: a stepped
 * transaction whose first step is CreateRootText and whose second step is InsertText into the
 * identity that the first step reported. Returns 1 on success and leaves the commit result in
 * `out_commit` for the caller to free. */
static int commit_root_text_with(
    ArcaRuntime *runtime,
    const char *text,
    ArcaId16 *out_text,
    ArcaCommitResult *out_commit
) {
    static const uint8_t create[] = {0x82u, 0x0fu, 0x80u};
    uint64_t handle = 0u;
    ArcaByteBuffer patches;
    ArcaByteBuffer created;
    CborBuf step;
    int ok;
    memset(&patches, 0, sizeof(patches));
    memset(&created, 0, sizeof(created));
    memset(out_commit, 0, sizeof(*out_commit));
    if (arca_runtime_begin_transaction(runtime, 1u, &handle) != ARCA_STATUS_OK) {
        return 0;
    }
    if (arca_runtime_execute_host_command(
            runtime, handle, create, (uint64_t)sizeof(create), &patches, &created
        ) != ARCA_STATUS_OK) {
        return 0;
    }
    ok = created.len == 20u && created_entry(&created, 0u, 3u, out_text);
    arca_buffer_free(&patches);
    arca_buffer_free(&created);
    if (!ok) {
        return 0;
    }
    /* InsertText is the grammar tag 1 with [text_id, scalar_index, text]. */
    step.len = 0u;
    cb_head(&step, 4u, 2u);
    cb_head(&step, 0u, 1u);
    cb_head(&step, 4u, 3u);
    cb_bytes(&step, out_text->bytes, 16u);
    cb_head(&step, 0u, 0u);
    cb_text(&step, text);
    if (arca_runtime_execute_host_command(
            runtime, handle, step.bytes, (uint64_t)step.len, &patches, &created
        ) != ARCA_STATUS_OK) {
        return 0;
    }
    arca_buffer_free(&patches);
    arca_buffer_free(&created);
    return arca_runtime_commit_transaction(runtime, handle, out_commit) == ARCA_STATUS_OK;
}

/* CreateComponent (tag 6) of an official definition: [6, [[type_id, 1, hash], fields, refs]]. The
 * caller writes the two maps through `fields` and `refs` (each already a complete CBOR map). */
static void build_create_component(
    CborBuf *buffer,
    const char *type_id,
    const uint8_t hash[32],
    const CborBuf *fields,
    const CborBuf *refs
) {
    buffer->len = 0u;
    cb_head(buffer, 4u, 2u);
    cb_head(buffer, 0u, 6u);
    cb_head(buffer, 4u, 3u);
    cb_head(buffer, 4u, 3u);
    cb_text(buffer, type_id);
    cb_head(buffer, 0u, 1u);
    cb_bytes(buffer, hash, 32u);
    memcpy(buffer->bytes + buffer->len, fields->bytes, fields->len);
    buffer->len += fields->len;
    memcpy(buffer->bytes + buffer->len, refs->bytes, refs->len);
    buffer->len += refs->len;
}

/* A reference map { "source": [scope, dataset] }. */
static void build_source_reference(CborBuf *refs, const ArcaId16 *scope, const ArcaId16 *dataset) {
    refs->len = 0u;
    cb_head(refs, 5u, 1u);
    cb_text(refs, "source");
    cb_head(refs, 4u, 2u);
    cb_bytes(refs, scope->bytes, 16u);
    cb_bytes(refs, dataset->bytes, 16u);
}

/* SetField (tag 7) on the cells map of a dataset: [7, [dataset, "cells", key, [1, value]]] where the
 * key is the lowercase hex of the canonical CBOR of [row, field] (ADR-0023 rule D2). */
static void build_set_cell(
    CborBuf *buffer,
    const ArcaId16 *dataset,
    const char *row,
    const char *field,
    int is_text,
    const char *text_value,
    uint8_t int_value
) {
    CborBuf key;
    char key_hex[64];
    size_t position;
    key.len = 0u;
    cb_head(&key, 4u, 2u);
    cb_text(&key, row);
    cb_text(&key, field);
    for (position = 0u; position < key.len; position++) {
        snprintf(key_hex + 2u * position, 3u, "%02x", key.bytes[position]);
    }
    buffer->len = 0u;
    cb_head(buffer, 4u, 2u);
    cb_head(buffer, 0u, 7u);
    cb_head(buffer, 4u, 4u);
    cb_bytes(buffer, dataset->bytes, 16u);
    cb_text(buffer, "cells");
    cb_text(buffer, key_hex);
    cb_head(buffer, 4u, 2u);
    cb_head(buffer, 0u, 1u);
    if (is_text) {
        cb_text(buffer, text_value);
    } else {
        cb_head(buffer, 0u, int_value);
    }
}

/* RM7a (native-abi 1.2): applies the outbound change of a local commit to `peer` and requires the
 * peer to accept it at once and reach the same state hash. */
static int forward_commit(ArcaRuntime *peer, const ArcaCommitResult *commit) {
    ArcaApplyResult applied;
    int ok;
    memset(&applied, 0, sizeof(applied));
    ok = arca_runtime_apply_change(
             peer, commit->outbound_change.ptr, commit->outbound_change.len, &applied
         ) == ARCA_STATUS_OK &&
         applied.pending_changes == 0u &&
         memcmp(applied.state_hash.bytes, commit->state_hash.bytes, 32u) == 0;
    arca_apply_result_free(&applied);
    return ok;
}

/* Requires arca_runtime_can_undo and arca_runtime_can_redo to report the expected flags. */
static int session_flags(const ArcaRuntime *runtime, uint8_t expect_undo, uint8_t expect_redo) {
    uint8_t can_undo = 9u;
    uint8_t can_redo = 9u;
    return arca_runtime_can_undo(runtime, &can_undo) == ARCA_STATUS_OK &&
           arca_runtime_can_redo(runtime, &can_redo) == ARCA_STATUS_OK &&
           can_undo == expect_undo && can_redo == expect_redo;
}

/* Undoes (or, with `redo` != 0, redoes) one session entry and requires `expect_performed`. A
 * replay that did nothing leaves a zeroed result; a performed replay is a local change that the
 * peer converges on, and when `expect_first_patch_kind` is not 0xff its first patch has that kind. */
static int replay_session(
    ArcaRuntime *runtime,
    ArcaRuntime *peer,
    int redo,
    uint8_t expect_performed,
    uint8_t expect_first_patch_kind
) {
    ArcaCommitResult commit;
    uint8_t performed = 9u;
    arca_status_t status;
    int ok;
    memset(&commit, 0, sizeof(commit));
    status = redo ? arca_runtime_redo(runtime, &performed, &commit)
                  : arca_runtime_undo(runtime, &performed, &commit);
    if (status != ARCA_STATUS_OK || performed != expect_performed) {
        arca_commit_result_free(&commit);
        return 0;
    }
    if (performed == 0u) {
        return commit.outbound_change.ptr == NULL && commit.outbound_change.owner == NULL &&
               commit.patch_list_cbor.owner == NULL && commit.created_cbor.owner == NULL &&
               commit.patch_format_version == 0u;
    }
    ok = commit.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1 &&
         commit.outbound_change.len > 0u && forward_commit(peer, &commit);
    if (ok && expect_first_patch_kind != 0xffu) {
        ok = commit.patch_list_cbor.len >= 3u && commit.patch_list_cbor.ptr[1] == 0x82u &&
             commit.patch_list_cbor.ptr[2] == expect_first_patch_kind;
        if (!ok) {
            uint64_t shown;
            fprintf(stderr, "replay patch list (%llu bytes):", (unsigned long long)commit.patch_list_cbor.len);
            for (shown = 0u; shown < commit.patch_list_cbor.len && shown < 24u; ++shown) {
                fprintf(stderr, " %02x", commit.patch_list_cbor.ptr[shown]);
            }
            fprintf(stderr, "\n");
        }
    }
    arca_commit_result_free(&commit);
    return ok;
}

/* Requires the visible text of `text` to equal `expected`. */
static int visible_equals(const ArcaRuntime *runtime, ArcaId16 text, const char *expected) {
    ArcaByteBuffer visible;
    int ok;
    memset(&visible, 0, sizeof(visible));
    if (arca_runtime_visible_text(runtime, text, &visible) != ARCA_STATUS_OK) {
        return 0;
    }
    ok = visible.len == (uint64_t)strlen(expected) &&
         (visible.len == 0u || memcmp(visible.ptr, expected, (size_t)visible.len) == 0);
    arca_buffer_free(&visible);
    return ok;
}

/* Minimal canonical CBOR reader helpers for v1.3 consumer checks (`[* bstr]`, `successor-id-map`,
 * `budget-report-view`). Strict bounds checking ensures zero ASan/UBSan violations. */
static int cbor_read_head(
    const uint8_t *buf,
    size_t len,
    size_t *pos,
    uint8_t *out_major,
    uint64_t *out_val
) {
    uint8_t b;
    uint8_t ai;
    if (*pos >= len) {
        return 0;
    }
    b = buf[(*pos)++];
    *out_major = (uint8_t)(b >> 5);
    ai = (uint8_t)(b & 0x1fu);
    if (ai < 24u) {
        *out_val = (uint64_t)ai;
        return 1;
    }
    if (ai == 24u) {
        if (*pos + 1u > len) {
            return 0;
        }
        *out_val = (uint64_t)buf[(*pos)++];
        return 1;
    }
    if (ai == 25u) {
        if (*pos + 2u > len) {
            return 0;
        }
        *out_val = ((uint64_t)buf[*pos] << 8) | (uint64_t)buf[*pos + 1u];
        *pos += 2u;
        return 1;
    }
    if (ai == 26u) {
        if (*pos + 4u > len) {
            return 0;
        }
        *out_val = ((uint64_t)buf[*pos] << 24) | ((uint64_t)buf[*pos + 1u] << 16) |
                   ((uint64_t)buf[*pos + 2u] << 8) | (uint64_t)buf[*pos + 3u];
        *pos += 4u;
        return 1;
    }
    return 0;
}

static int cbor_read_bstr(
    const uint8_t *buf,
    size_t len,
    size_t *pos,
    const uint8_t **out_ptr,
    size_t *out_len
) {
    uint8_t major = 0u;
    uint64_t n = 0u;
    if (!cbor_read_head(buf, len, pos, &major, &n) || major != 2u || n > (uint64_t)(len - *pos)) {
        return 0;
    }
    *out_ptr = buf + *pos;
    *out_len = (size_t)n;
    *pos += (size_t)n;
    return 1;
}

/* Parses a CBOR array of byte strings (`[* bstr]`) into a heap-allocated ArcaByteSlice array.
 * Caller frees `*out_slices` with `free()`. */
static int cbor_parse_bstr_array(
    const ArcaByteBuffer *cbor,
    ArcaByteSlice **out_slices,
    uint64_t *out_count
) {
    size_t pos = 0u;
    uint8_t major = 0u;
    uint64_t count = 0u;
    uint64_t i;
    ArcaByteSlice *slices = NULL;
    *out_slices = NULL;
    *out_count = 0u;
    if (cbor->ptr == NULL || cbor->len == 0u) {
        return 0;
    }
    if (!cbor_read_head(cbor->ptr, (size_t)cbor->len, &pos, &major, &count) || major != 4u) {
        return 0;
    }
    if (count > 0u) {
        slices = (ArcaByteSlice *)malloc((size_t)count * sizeof(ArcaByteSlice));
        if (slices == NULL) {
            return 0;
        }
        for (i = 0u; i < count; ++i) {
            const uint8_t *item_ptr = NULL;
            size_t item_len = 0u;
            if (!cbor_read_bstr(cbor->ptr, (size_t)cbor->len, &pos, &item_ptr, &item_len)) {
                free(slices);
                return 0;
            }
            slices[i].ptr = item_ptr;
            slices[i].len = (uint64_t)item_len;
        }
    }
    if (pos != (size_t)cbor->len) {
        free(slices);
        return 0;
    }
    *out_slices = slices;
    *out_count = count;
    return 1;
}

/* Looks up `old_id` in a canonical `[* [id16, id16]]` array starting at `*pos`, advancing `*pos`
 * past the array. Sets `*found = 1` and writes `*out_new` if matched. */
static int cbor_scan_id_pairs(
    const uint8_t *buf,
    size_t len,
    size_t *pos,
    const ArcaId16 *old_id,
    ArcaId16 *out_new,
    int *found,
    uint64_t *out_count
) {
    uint8_t major = 0u;
    uint64_t count = 0u;
    uint64_t i;
    *found = 0;
    if (!cbor_read_head(buf, len, pos, &major, &count) || major != 4u) {
        return 0;
    }
    *out_count = count;
    for (i = 0u; i < count; ++i) {
        uint64_t pair_len = 0u;
        const uint8_t *k_ptr = NULL;
        const uint8_t *v_ptr = NULL;
        size_t k_len = 0u;
        size_t v_len = 0u;
        if (!cbor_read_head(buf, len, pos, &major, &pair_len) || major != 4u || pair_len != 2u) {
            return 0;
        }
        if (!cbor_read_bstr(buf, len, pos, &k_ptr, &k_len) || k_len != 16u ||
            !cbor_read_bstr(buf, len, pos, &v_ptr, &v_len) || v_len != 16u) {
            return 0;
        }
        if (memcmp(k_ptr, old_id->bytes, 16u) == 0) {
            memcpy(out_new->bytes, v_ptr, 16u);
            *found = 1;
        }
    }
    return 1;
}

/* Encodes an AttachComponent (tag 9) host command for either ScopeRoot (`slot_name == NULL`) or
 * ComponentSlot (`parent_id` + `slot_name`). */
static void build_attach_component(
    CborBuf *buffer,
    const ArcaId16 *comp_id,
    const ArcaId16 *parent_id,
    const char *slot_name
) {
    buffer->len = 0u;
    cb_head(buffer, 4u, 2u);
    cb_head(buffer, 0u, 9u);
    cb_head(buffer, 4u, 4u);
    cb_bytes(buffer, comp_id->bytes, 16u);
    if (slot_name == NULL) {
        cb_head(buffer, 4u, 1u);
        cb_head(buffer, 0u, 0u);
    } else {
        cb_head(buffer, 4u, 3u);
        cb_head(buffer, 0u, 1u);
        cb_bytes(buffer, parent_id->bytes, 16u);
        cb_text(buffer, slot_name);
    }
    cb_head(buffer, 4u, 1u);
    cb_head(buffer, 0u, 0u);
    cb_head(buffer, 4u, 1u);
    cb_head(buffer, 0u, 1u);
}

int main(void) {
    /* 1. Version & capability negotiation */
    ArcaAbiVersion ver = arca_abi_version();
    CHECK(ARCA_ABI_VERSION_MAJOR == 1u, "ARCA_ABI_VERSION_MAJOR == 1");
    CHECK(ARCA_ABI_VERSION_MINOR == 3u, "ARCA_ABI_VERSION_MINOR == 3");
    CHECK(ver.major == 1u, "abi major == 1");
    CHECK(ver.minor == 3u, "abi minor == 3");

    ArcaAbiVersion actual;
    uint16_t minimum_minor;
    for (minimum_minor = 0u; minimum_minor <= 3u; ++minimum_minor) {
        memset(&actual, 0, sizeof(actual));
        CHECK(
            arca_abi_check_version(1u, minimum_minor, &actual) == ARCA_STATUS_OK,
            "arca_abi_check_version(1, 0..=3)"
        );
        CHECK(actual.major == 1u && actual.minor == 3u, "actual version 1.3 for min 1.0..=1.3");
        CHECK(
            arca_abi_check_version(1u, minimum_minor, NULL) == ARCA_STATUS_OK,
            "arca_abi_check_version(1, 0..=3, NULL)"
        );
    }

    ArcaAbiVersion bad_minor_actual;
    memset(&bad_minor_actual, 0, sizeof(bad_minor_actual));
    CHECK(
        arca_abi_check_version(1u, 4u, &bad_minor_actual) ==
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
        "minimum_minor 4 rejected"
    );
    CHECK(bad_minor_actual.major == 1u && bad_minor_actual.minor == 3u, "actual populated on minor mismatch");

    ArcaErrorDetail minor_err;
    memset(&minor_err, 0, sizeof(minor_err));
    CHECK(arca_last_thread_error(&minor_err) == ARCA_STATUS_OK, "arca_last_thread_error on minor mismatch");
    CHECK(
        minor_err.status == ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION &&
            minor_err.subcode == ARCA_SUBCODE_ARTIFACT_NATIVE_ABI &&
            minor_err.primary_value == ((1ull << 16) | 4ull) &&
            minor_err.secondary_value == ((1ull << 16) | 3ull),
        "minor mismatch detail values"
    );

    ArcaAbiVersion bad_actual;
    memset(&bad_actual, 0, sizeof(bad_actual));
    CHECK(
        arca_abi_check_version(2u, 0u, &bad_actual) ==
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
        "mismatch major version rejected"
    );
    CHECK(bad_actual.major == 1u && bad_actual.minor == 3u, "actual populated on mismatch");

    ArcaErrorDetail thread_err;
    memset(&thread_err, 0, sizeof(thread_err));
    CHECK(arca_last_thread_error(&thread_err) == ARCA_STATUS_OK, "arca_last_thread_error");
    CHECK(
        thread_err.status == ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
        "thread_err.status == UnsupportedArtifactVersion"
    );
    CHECK(
        thread_err.subcode == ARCA_SUBCODE_ARTIFACT_NATIVE_ABI,
        "thread_err.subcode == NativeAbi"
    );
    CHECK(
        thread_err.primary_value == (2ull << 16) &&
            thread_err.secondary_value == ((1ull << 16) | 3ull),
        "major mismatch detail values"
    );

    ArcaAbiCapabilities caps;
    memset(&caps, 0, sizeof(caps));
    CHECK(arca_abi_capabilities(&caps) == ARCA_STATUS_OK, "arca_abi_capabilities");
    CHECK(caps.abi_version.major == 1u && caps.abi_version.minor == 3u, "caps.abi_version 1.3");
    /* ADR-0021: one current version per artifact. */
    CHECK(caps.default_change_body_version == 2u, "default_change_body_version == 2");
    CHECK(caps.default_canonical_state_epoch == 4u, "default_canonical_state_epoch == 4");
    CHECK(caps.default_snapshot_format_version == 4u, "default_snapshot_format_version == 4");
    CHECK(caps.default_protocol_version == 4u, "default_protocol_version == 4");
    CHECK(caps.supported_change_body_mask == (1u << 1), "supported_change_body_mask == {2}");
    CHECK(caps.supported_state_epoch_mask == (1u << 3), "supported_state_epoch_mask == {4}");
    CHECK(
        caps.supported_snapshot_version_mask == (1u << 3),
        "supported_snapshot_version_mask == {4}"
    );
    CHECK(
        caps.supported_protocol_version_mask == (1u << 3),
        "supported_protocol_version_mask == {4}"
    );
    CHECK(caps.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1, "patch_format_version");
    CHECK(caps.text_anchor_version == ARCA_TEXT_ANCHOR_VERSION_V1, "text_anchor_version");
    CHECK(ARCA_CAP_NATIVE_ABI_V1_3 == (1u << 8), "ARCA_CAP_NATIVE_ABI_V1_3 == (1u << 8)");
    CHECK(ARCA_CAP_ALL == 0x000001E5u, "ARCA_CAP_ALL == 0x000001E5u");
    CHECK(caps.capability_flags == 0x000001E5u, "capability_flags == 0x000001E5u");
    CHECK((caps.capability_flags & (1u << 1)) == 0u, "bit 1 durable authoring sessions is not set");
    CHECK(
        (caps.capability_flags & ARCA_CAP_GENERIC_HOST_COMMANDS) != 0u,
        "the generic host-command capability is advertised"
    );
    CHECK(
        (caps.capability_flags & ARCA_CAP_GENERIC_READS) != 0u,
        "the generic read capability is advertised"
    );
    CHECK(
        (caps.capability_flags & ARCA_CAP_NATIVE_ABI_V1_3) != 0u,
        "the native-abi 1.3 capability is advertised"
    );
    CHECK(caps.reserved == 0u, "caps.reserved == 0");

    /* RM4.5 F2: the layout record equals the structs of the header that this consumer compiled. */
    ArcaAbiLayout layout;
    memset(&layout, 0xA5, sizeof(layout));
    CHECK(arca_abi_layout(&layout) == ARCA_STATUS_OK, "arca_abi_layout");
    CHECK(layout.command_size == (uint32_t)sizeof(ArcaCommand), "layout.command_size == sizeof(ArcaCommand)");
    CHECK(
        layout.commit_result_size == (uint32_t)sizeof(ArcaCommitResult),
        "layout.commit_result_size == sizeof(ArcaCommitResult)"
    );
    CHECK(layout.command_size == 112u && layout.commit_result_size == 144u, "the layout record sizes");
    CHECK(arca_abi_layout(NULL) == ARCA_STATUS_NULL_POINTER, "arca_abi_layout(NULL) is NULL_POINTER");

    /* 2. Total status message & code name over arbitrary uint32_t */
    CHECK(strcmp(arca_status_code_name(ARCA_STATUS_OK), "Ok") == 0, "status name Ok");
    CHECK(strcmp(arca_status_message(ARCA_STATUS_OK), "ok") == 0, "status msg ok");
    CHECK(
        strcmp(arca_status_code_name(ARCA_STATUS_HANDLE_BUSY), "HandleBusy") == 0,
        "status name HandleBusy"
    );
    CHECK(
        strcmp(arca_status_code_name(ARCA_STATUS_HANDLE_POISONED), "HandlePoisoned") == 0,
        "status name HandlePoisoned"
    );
    CHECK(
        strcmp(arca_status_code_name(ARCA_STATUS_PANIC), "Panic") == 0,
        "status name Panic"
    );

    const uint32_t unknown_codes[5] = {29u, 99u, 254u, 1000u, 0xffffffffu};
    for (size_t i = 0; i < 5u; ++i) {
        CHECK(
            strcmp(arca_status_code_name(unknown_codes[i]), "UnknownStatus") == 0,
            "unknown status code name fallback"
        );
        CHECK(
            strcmp(arca_status_message(unknown_codes[i]), "unknown status code") == 0,
            "unknown status message fallback"
        );
    }

    /* 3. Constructors and entry zero-initialization on error */
    ArcaId16 doc_id = make_id(0x01u);
    ArcaId16 scope_id = make_id(0x02u);
    ArcaId16 text_id = make_id(0x00u);
    ArcaId16 actor_a = make_id(0x0au);
    ArcaId16 actor_b = make_id(0x0bu);

    ArcaRuntime *bad_rt = (ArcaRuntime *)(uintptr_t)0xdeadbeefu;
    CHECK(
        arca_runtime_from_snapshot(NULL, 0u, actor_a, &bad_rt) == ARCA_STATUS_CODEC_ERROR,
        "empty snapshot input rejected"
    );
    CHECK(bad_rt == NULL, "out_runtime zeroed to NULL on error");

    ArcaRuntime *rt_a = NULL;
    ArcaRuntime *rt_b = NULL;
    CHECK(arca_runtime_new(doc_id, scope_id, actor_a, &rt_a) == ARCA_STATUS_OK, "create rt_a");
    CHECK(arca_runtime_new(doc_id, scope_id, actor_b, &rt_b) == ARCA_STATUS_OK, "create rt_b");
    CHECK(rt_a != NULL && rt_b != NULL, "runtime handles non-null");

    uint8_t poisoned = 99u;
    CHECK(arca_runtime_is_poisoned(rt_a, &poisoned) == ARCA_STATUS_OK, "is_poisoned");
    CHECK(poisoned == 0u, "handle not poisoned");

    /* Component registry identity: the official registry, epoch 2. The hash is
     * `registry_hash` of `empty-v4` in block-kernel-v4-goldens.json. */
    uint8_t expected_registry_hash[32];
    CHECK(parse_hex32(getenv("ARCA_EXPECTED_REGISTRY_HASH"), expected_registry_hash), "ARCA_EXPECTED_REGISTRY_HASH names the golden value");
    ArcaHash32 registry_hash;
    memset(&registry_hash, 0, sizeof(registry_hash));
    CHECK(
        arca_runtime_official_registry_sha256(rt_a, &registry_hash) == ARCA_STATUS_OK,
        "arca_runtime_official_registry_sha256"
    );
    CHECK(
        memcmp(registry_hash.bytes, expected_registry_hash, 32u) == 0,
        "registry hash matches the official registry file"
    );
    CHECK(
        arca_runtime_official_registry_sha256(rt_a, NULL) == ARCA_STATUS_NULL_POINTER,
        "registry identity rejects NULL out_hash"
    );

    /* A root text is created by a host command and read back from the commit result (RT1); the
     * runtime of the other actor learns it by applying the creating change. */
    ArcaCommitResult root_commit;
    ArcaApplyResult root_apply;
    memset(&root_apply, 0, sizeof(root_apply));
    CHECK(create_root_text(rt_a, &text_id, &root_commit), "CreateRootText on rt_a reports the root text");
    CHECK(
        arca_runtime_apply_change(
            rt_b,
            root_commit.outbound_change.ptr,
            root_commit.outbound_change.len,
            &root_apply
        ) == ARCA_STATUS_OK && root_apply.accepted_changes == 1u,
        "apply_change of the root text creation on rt_b"
    );
    arca_apply_result_free(&root_apply);
    arca_commit_result_free(&root_commit);

    /* 4. Uninitialized / garbage output struct cleared on error */
    ArcaCommitResult garbage_commit;
    memset(&garbage_commit, 0xa5, sizeof(garbage_commit));
    const uint8_t bad_utf8[2] = {0xffu, 0xffu};
    CHECK(
        arca_runtime_insert_text(rt_a, text_id, 0u, bad_utf8, 2u, &garbage_commit) ==
            ARCA_STATUS_INVALID_UTF8,
        "invalid utf-8 rejected"
    );
    CHECK(
        garbage_commit.outbound_change.ptr == NULL &&
            garbage_commit.outbound_change.len == 0u &&
            garbage_commit.outbound_change.owner == NULL,
        "garbage_commit.outbound_change zeroed on error"
    );
    CHECK(
        garbage_commit.patch_list_cbor.ptr == NULL &&
            garbage_commit.patch_list_cbor.len == 0u &&
            garbage_commit.patch_list_cbor.owner == NULL,
        "garbage_commit.patch_list_cbor zeroed on error"
    );
    /* Safe to call free after failure */
    arca_commit_result_free(&garbage_commit);

    ArcaErrorDetail rt_err;
    memset(&rt_err, 0, sizeof(rt_err));
    CHECK(arca_runtime_last_error(rt_a, &rt_err) == ARCA_STATUS_OK, "arca_runtime_last_error");
    CHECK(rt_err.status == ARCA_STATUS_INVALID_UTF8, "runtime last_error recorded InvalidUtf8");

    /* 5. Commit, apply, visible text, state hash, and snapshot round-trip */
    const char *msg = "hello from C";
    ArcaCommitResult commit;
    memset(&commit, 0, sizeof(commit));
    CHECK(
        arca_runtime_insert_text(
            rt_a,
            text_id,
            0u,
            (const uint8_t *)msg,
            (uint64_t)strlen(msg),
            &commit
        ) == ARCA_STATUS_OK,
        "insert_text on rt_a"
    );
    CHECK(commit.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1, "commit patch version");
    CHECK(
        commit.outbound_change.ptr != NULL && commit.outbound_change.len > 0u &&
            commit.outbound_change.owner != NULL,
        "outbound_change populated"
    );
    CHECK(
        commit.patch_list_cbor.ptr != NULL && commit.patch_list_cbor.len > 0u &&
            commit.patch_list_cbor.owner != NULL,
        "commit patch_list_cbor populated"
    );

    ArcaApplyResult apply;
    memset(&apply, 0, sizeof(apply));
    CHECK(
        arca_runtime_apply_change(
            rt_b,
            commit.outbound_change.ptr,
            commit.outbound_change.len,
            &apply
        ) == ARCA_STATUS_OK,
        "apply_change on rt_b"
    );
    CHECK(apply.accepted_changes == 1u && apply.pending_changes == 0u, "apply counts");
    CHECK(apply.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1, "apply patch version");
    CHECK(
        memcmp(commit.state_hash.bytes, apply.state_hash.bytes, 32u) == 0,
        "commit and apply state_hash match"
    );
    CHECK(
        apply.patch_list_cbor.len == commit.patch_list_cbor.len &&
            memcmp(
                apply.patch_list_cbor.ptr,
                commit.patch_list_cbor.ptr,
                (size_t)commit.patch_list_cbor.len
            ) == 0,
        "commit and apply patch_list_cbor match"
    );

    ArcaHash32 state_hash_b;
    memset(&state_hash_b, 0, sizeof(state_hash_b));
    CHECK(
        arca_runtime_state_hash(rt_b, &state_hash_b) == ARCA_STATUS_OK,
        "arca_runtime_state_hash"
    );
    CHECK(
        memcmp(state_hash_b.bytes, commit.state_hash.bytes, 32u) == 0,
        "state_hash_b matches commit.state_hash"
    );

    ArcaByteBuffer visible;
    memset(&visible, 0, sizeof(visible));
    CHECK(
        arca_runtime_visible_text(rt_b, text_id, &visible) == ARCA_STATUS_OK,
        "arca_runtime_visible_text"
    );
    CHECK(visible.len == (uint64_t)strlen(msg), "visible text len");
    CHECK(memcmp(visible.ptr, msg, strlen(msg)) == 0, "visible text content");

    /* Corrupt ptr and len in C before calling arca_buffer_free to verify
     * reclamation uses owner exclusively and zeroes all fields in place. */
    visible.ptr = (const uint8_t *)(uintptr_t)0x1234u;
    visible.len = 999999u;
    arca_buffer_free(&visible);
    CHECK(
        visible.ptr == NULL && visible.len == 0u && visible.owner == NULL,
        "arca_buffer_free zeroes struct"
    );
    /* Idempotent second free */
    arca_buffer_free(&visible);

    /* Snapshot export and direct restore */
    ArcaSnapshotArtifact snap;
    memset(&snap, 0, sizeof(snap));
    CHECK(arca_runtime_snapshot(rt_b, &snap) == ARCA_STATUS_OK, "arca_runtime_snapshot");
    CHECK(snap.snapshot_format_version == 4u, "snapshot_format_version == 4");
    CHECK(snap.canonical_state_epoch == 4u, "canonical_state_epoch == 4");
    CHECK(
        memcmp(snap.kernel_state_hash.bytes, state_hash_b.bytes, 32u) == 0,
        "snapshot kernel_state_hash matches"
    );

    ArcaRuntime *rt_restored = NULL;
    CHECK(
        arca_runtime_from_snapshot(
            snap.snapshot_blob_bytes.ptr,
            snap.snapshot_blob_bytes.len,
            actor_b,
            &rt_restored
        ) == ARCA_STATUS_OK,
        "restore snapshot"
    );
    CHECK(rt_restored != NULL, "rt_restored non-null");

    ArcaHash32 restored_hash;
    memset(&restored_hash, 0, sizeof(restored_hash));
    CHECK(
        arca_runtime_state_hash(rt_restored, &restored_hash) == ARCA_STATUS_OK,
        "restored state_hash"
    );
    CHECK(
        memcmp(restored_hash.bytes, state_hash_b.bytes, 32u) == 0,
        "restored state_hash matches"
    );

    ArcaSnapshotArtifact snap_restored;
    memset(&snap_restored, 0, sizeof(snap_restored));
    CHECK(
        arca_runtime_snapshot(rt_restored, &snap_restored) == ARCA_STATUS_OK,
        "snapshot of restored runtime"
    );
    CHECK(
        snap_restored.snapshot_blob_bytes.len == snap.snapshot_blob_bytes.len &&
            memcmp(
                snap_restored.snapshot_blob_bytes.ptr,
                snap.snapshot_blob_bytes.ptr,
                (size_t)snap.snapshot_blob_bytes.len
            ) == 0,
        "restored runtime re-exports the snapshot blob byte-identically"
    );
    CHECK(
        memcmp(snap_restored.snapshot_blob_hash.bytes, snap.snapshot_blob_hash.bytes, 32u) == 0,
        "restored snapshot_blob_hash matches"
    );

    ArcaHash32 restored_registry_hash;
    memset(&restored_registry_hash, 0, sizeof(restored_registry_hash));
    CHECK(
        arca_runtime_official_registry_sha256(rt_restored, &restored_registry_hash) ==
            ARCA_STATUS_OK,
        "restored registry identity"
    );
    CHECK(
        memcmp(restored_registry_hash.bytes, expected_registry_hash, 32u) == 0,
        "restored runtime pins the official registry"
    );

    /* An unknown snapshot-blob version is rejected at the boundary. The last
     * canonical field of the blob is `snapshot_format_version` (a 23-byte text
     * key followed by the one-byte version); version 5 is unknown. This is the
     * mutation `snapshot-unknown-version` of contract-rejections.json applies. */
    {
        static const char version_key[] = "snapshot_format_version";
        const size_t key_len = sizeof(version_key) - 1u;
        const size_t blob_len = (size_t)snap.snapshot_blob_bytes.len;
        const uint8_t *blob = snap.snapshot_blob_bytes.ptr;
        CHECK(blob_len > key_len + 2u, "snapshot blob holds the version field");
        CHECK(
            blob[blob_len - key_len - 2u] == (uint8_t)(0x60u + key_len) &&
                memcmp(blob + blob_len - key_len - 1u, version_key, key_len) == 0 &&
                blob[blob_len - 1u] == 0x04u,
            "snapshot blob ends with snapshot_format_version 4"
        );
        uint8_t *unknown_version = (uint8_t *)malloc(blob_len);
        CHECK(unknown_version != NULL, "allocate unknown-version blob");
        memcpy(unknown_version, blob, blob_len);
        unknown_version[blob_len - 1u] = 0x05u;
        ArcaRuntime *rejected_rt = (ArcaRuntime *)(uintptr_t)0xdeadbeefu;
        arca_status_t rejected_status = arca_runtime_from_snapshot(
            unknown_version,
            (uint64_t)blob_len,
            actor_b,
            &rejected_rt
        );
        free(unknown_version);
        CHECK(
            rejected_status == ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
            "unknown snapshot-blob version rejected"
        );
        CHECK(rejected_rt == NULL, "rejected restore leaves out_runtime NULL");
        ArcaErrorDetail version_err;
        memset(&version_err, 0, sizeof(version_err));
        CHECK(arca_last_thread_error(&version_err) == ARCA_STATUS_OK, "version rejection detail");
        CHECK(
            version_err.status == ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION &&
                version_err.subcode == ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB &&
                version_err.primary_value == 5u &&
                version_err.secondary_value == (1u << 3),
            "version rejection reports snapshot-blob 5 against supported {4}"
        );
    }

    /* Idempotent teardown of all results, artifacts, and handles */
    arca_commit_result_free(&commit);
    arca_commit_result_free(&commit);
    arca_apply_result_free(&apply);
    arca_apply_result_free(&apply);
    arca_snapshot_artifact_free(&snap);
    arca_snapshot_artifact_free(&snap);
    arca_snapshot_artifact_free(&snap_restored);
    arca_snapshot_artifact_free(&snap_restored);

    /* 6. Semantic surface (W1.4-W1.6): commands, transactions, undo, anchors, projections */
    ArcaByteBuffer anchor_buf;
    memset(&anchor_buf, 0, sizeof(anchor_buf));
    CHECK(
        arca_runtime_anchor_at(
            rt_a,
            text_id,
            5u,
            ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT,
            &anchor_buf
        ) == ARCA_STATUS_OK,
        "arca_runtime_anchor_at"
    );
    CHECK(anchor_buf.ptr != NULL && anchor_buf.len > 0u, "anchor_buf non-empty");

    uint64_t resolved_idx = 999u;
    CHECK(
        arca_runtime_resolve_anchor(
            rt_b,
            anchor_buf.ptr,
            anchor_buf.len,
            &resolved_idx
        ) == ARCA_STATUS_OK,
        "arca_runtime_resolve_anchor"
    );
    CHECK(resolved_idx == 5u, "resolved anchor index == 5");
    arca_buffer_free(&anchor_buf);

    /* Marks, comments, text blocks, datasets, views, projections */
    const uint8_t cbor_bool_true[1] = {0xf5u};
    ArcaCommitResult mark_commit;
    memset(&mark_commit, 0, sizeof(mark_commit));
    CHECK(
        arca_runtime_set_mark(
            rt_a,
            text_id,
            0u,
            5u,
            (const uint8_t *)"core.bold",
            9u,
            cbor_bool_true,
            1u,
            ARCA_MARK_BOUNDARY_EXPANDING,
            &mark_commit
        ) == ARCA_STATUS_OK,
        "arca_runtime_set_mark"
    );
    arca_commit_result_free(&mark_commit);

    CHECK(
        arca_runtime_clear_mark(
            rt_a,
            text_id,
            0u,
            5u,
            (const uint8_t *)"core.bold",
            9u,
            ARCA_MARK_BOUNDARY_FIXED,
            &mark_commit
        ) == ARCA_STATUS_OK,
        "arca_runtime_clear_mark"
    );
    arca_commit_result_free(&mark_commit);

    CHECK(
        arca_runtime_create_text_comment(
            rt_a,
            text_id,
            0u,
            5u,
            (const uint8_t *)"note",
            4u,
            (const uint8_t *)"alice",
            5u,
            NULL,
            0u,
            &mark_commit
        ) == ARCA_STATUS_OK,
        "arca_runtime_create_text_comment"
    );
    /* The host passes no comment identifier: the runtime derives the thread identity and the host
     * reads it back from the CommentChanged patch of the commit result. */
    ArcaId16 derived_comment_id;
    memset(&derived_comment_id, 0, sizeof(derived_comment_id));
    CHECK(
        created_identity(&mark_commit, 1u, 3u, 0x81u, &derived_comment_id),
        "create_text_comment reports its identity in one CommentChanged patch"
    );
    {
        ArcaId16 zero_id;
        memset(&zero_id, 0, sizeof(zero_id));
        CHECK(
            memcmp(derived_comment_id.bytes, zero_id.bytes, 16u) != 0,
            "the derived comment identity is not the zero identifier"
        );
    }
    arca_commit_result_free(&mark_commit);

    uint64_t c_start = 999u;
    uint64_t c_end = 999u;
    CHECK(
        arca_runtime_resolve_comment_range(rt_a, derived_comment_id, &c_start, &c_end) ==
            ARCA_STATUS_OK,
        "arca_runtime_resolve_comment_range"
    );
    CHECK(c_start == 0u && c_end == 5u, "resolved comment range [0, 5)");

    /* RM4.5 R5: the component commands are host commands. The host reads the hash of each
     * official definition from arca_runtime_registry_keys and builds CreateComponent,
     * AttachComponent, and SetField; every created identity comes from the commit result. */
    ArcaByteBuffer registry_keys;
    uint8_t heading_hash[32];
    uint8_t dataset_hash[32];
    uint8_t table_hash[32];
    uint8_t chart_hash[32];
    memset(&registry_keys, 0, sizeof(registry_keys));
    CHECK(
        arca_runtime_registry_keys(rt_a, &registry_keys) == ARCA_STATUS_OK,
        "arca_runtime_registry_keys"
    );
    CHECK(find_definition_hash(&registry_keys, "core.heading", heading_hash), "core.heading key");
    CHECK(find_definition_hash(&registry_keys, "core.dataset", dataset_hash), "core.dataset key");
    CHECK(find_definition_hash(&registry_keys, "core.table-view", table_hash), "core.table-view key");
    CHECK(find_definition_hash(&registry_keys, "core.chart-view", chart_hash), "core.chart-view key");
    arca_buffer_free(&registry_keys);

    CborBuf no_fields;
    CborBuf no_refs;
    CborBuf fields;
    CborBuf refs;
    CborBuf command;
    no_fields.len = 0u;
    cb_head(&no_fields, 5u, 0u);
    no_refs.len = 0u;
    cb_head(&no_refs, 5u, 0u);

    /* A heading is two steps of one transaction: its creation reports the component and its owned
     * text, and its placement names the component (ADR-0022 rule I4). */
    ArcaId16 block_id;
    ArcaId16 block_text_id;
    uint64_t block_tx = 0u;
    ArcaByteBuffer block_patches;
    ArcaByteBuffer block_created;
    memset(&block_patches, 0, sizeof(block_patches));
    memset(&block_created, 0, sizeof(block_created));
    fields.len = 0u;
    cb_head(&fields, 5u, 1u);
    cb_text(&fields, "level");
    cb_head(&fields, 0u, 2u);
    build_create_component(&command, "core.heading", heading_hash, &fields, &no_refs);
    CHECK(
        arca_runtime_begin_transaction(rt_a, 1u, &block_tx) == ARCA_STATUS_OK,
        "begin the heading transaction"
    );
    CHECK(
        arca_runtime_execute_host_command(
            rt_a, block_tx, command.bytes, (uint64_t)command.len, &block_patches, &block_created
        ) == ARCA_STATUS_OK,
        "execute_host_command CreateComponent heading"
    );
    CHECK(
        created_entry(&block_created, 0u, 0u, &block_id) &&
            created_entry(&block_created, 1u, 1u, &block_text_id),
        "the creating step reports the component and its owned text"
    );
    arca_buffer_free(&block_patches);
    arca_buffer_free(&block_created);
    command.len = 0u;
    cb_head(&command, 4u, 2u);
    cb_head(&command, 0u, 9u);
    cb_head(&command, 4u, 4u);
    cb_bytes(&command, block_id.bytes, 16u);
    cb_head(&command, 4u, 1u);
    cb_head(&command, 0u, 0u);
    cb_head(&command, 4u, 1u);
    cb_head(&command, 0u, 0u);
    cb_head(&command, 4u, 1u);
    cb_head(&command, 0u, 1u);
    CHECK(
        arca_runtime_execute_host_command(
            rt_a, block_tx, command.bytes, (uint64_t)command.len, &block_patches, &block_created
        ) == ARCA_STATUS_OK,
        "execute_host_command AttachComponent"
    );
    arca_buffer_free(&block_patches);
    arca_buffer_free(&block_created);
    CHECK(
        arca_runtime_commit_transaction(rt_a, block_tx, &mark_commit) == ARCA_STATUS_OK,
        "commit the heading transaction"
    );
    arca_commit_result_free(&mark_commit);

    ArcaByteBuffer block_order;
    memset(&block_order, 0, sizeof(block_order));
    CHECK(
        arca_runtime_text_block_order(rt_a, &block_order) == ARCA_STATUS_OK,
        "arca_runtime_text_block_order"
    );
    /* The text block order holds the one identity that the creating step reported. */
    CHECK(block_order.len == 16u, "block_order holds one 16-byte identity");
    CHECK(
        memcmp(block_order.ptr, block_id.bytes, 16u) == 0,
        "block_order is the component that the creating step reported"
    );
    CHECK(
        memcmp(block_order.ptr, block_text_id.bytes, 16u) != 0,
        "block_order is not the owned text identifier"
    );
    arca_buffer_free(&block_order);

    /* A dataset: CreateComponent of core.dataset with two columns. The key order of a column map
     * is the canonical order of the encoded keys: "type" before "field_id". */
    ArcaId16 dataset_id;
    memset(&dataset_id, 0, sizeof(dataset_id));
    fields.len = 0u;
    cb_head(&fields, 5u, 1u);
    cb_text(&fields, "columns");
    cb_head(&fields, 4u, 2u);
    cb_head(&fields, 5u, 2u);
    cb_text(&fields, "type");
    cb_text(&fields, "text");
    cb_text(&fields, "field_id");
    cb_text(&fields, "label");
    cb_head(&fields, 5u, 2u);
    cb_text(&fields, "type");
    cb_text(&fields, "int");
    cb_text(&fields, "field_id");
    cb_text(&fields, "value");
    build_create_component(&command, "core.dataset", dataset_hash, &fields, &no_refs);
    CHECK(
        arca_runtime_transact_host_command(
            rt_a, 1u, command.bytes, (uint64_t)command.len, &mark_commit
        ) == ARCA_STATUS_OK,
        "transact_host_command CreateComponent dataset"
    );
    CHECK(
        mark_commit.created_cbor.len == 20u &&
            created_entry(&mark_commit.created_cbor, 0u, 0u, &dataset_id),
        "a dataset reports its component and no owned text"
    );
    arca_commit_result_free(&mark_commit);

    build_set_cell(&command, &dataset_id, "r1", "label", 1, "Q1", 0u);
    CHECK(
        arca_runtime_transact_host_command(
            rt_a, 1u, command.bytes, (uint64_t)command.len, &mark_commit
        ) == ARCA_STATUS_OK,
        "transact_host_command SetField text cell"
    );
    arca_commit_result_free(&mark_commit);

    build_set_cell(&command, &dataset_id, "r1", "value", 0, NULL, 20u);
    CHECK(
        arca_runtime_transact_host_command(
            rt_a, 1u, command.bytes, (uint64_t)command.len, &mark_commit
        ) == ARCA_STATUS_OK,
        "transact_host_command SetField int cell"
    );
    arca_commit_result_free(&mark_commit);

    ArcaId16 table_view_id;
    ArcaId16 chart_view_id;
    memset(&table_view_id, 0, sizeof(table_view_id));
    memset(&chart_view_id, 0, sizeof(chart_view_id));
    /* A view reference is same_scope: it names the scope that the runtime was created with. */
    build_source_reference(&refs, &scope_id, &dataset_id);
    build_create_component(&command, "core.table-view", table_hash, &no_fields, &refs);
    CHECK(
        arca_runtime_transact_host_command(
            rt_a, 1u, command.bytes, (uint64_t)command.len, &mark_commit
        ) == ARCA_STATUS_OK,
        "transact_host_command CreateComponent table view"
    );
    CHECK(
        created_entry(&mark_commit.created_cbor, 0u, 0u, &table_view_id),
        "a table view reports its component"
    );
    arca_commit_result_free(&mark_commit);

    fields.len = 0u;
    cb_head(&fields, 5u, 2u);
    cb_text(&fields, "label_field");
    cb_text(&fields, "label");
    cb_text(&fields, "value_field");
    cb_text(&fields, "value");
    build_create_component(&command, "core.chart-view", chart_hash, &fields, &refs);
    CHECK(
        arca_runtime_transact_host_command(
            rt_a, 1u, command.bytes, (uint64_t)command.len, &mark_commit
        ) == ARCA_STATUS_OK,
        "transact_host_command CreateComponent chart view"
    );
    CHECK(
        created_entry(&mark_commit.created_cbor, 0u, 0u, &chart_view_id),
        "a chart view reports its component"
    );
    arca_commit_result_free(&mark_commit);

    ArcaByteBuffer proj_buf;
    memset(&proj_buf, 0, sizeof(proj_buf));
    CHECK(
        arca_runtime_table_projection(rt_a, table_view_id, &proj_buf) == ARCA_STATUS_OK,
        "arca_runtime_table_projection"
    );
    CHECK(proj_buf.ptr != NULL && proj_buf.len > 0u, "table projection non-empty");
    arca_buffer_free(&proj_buf);

    CHECK(
        arca_runtime_chart_projection(rt_a, chart_view_id, &proj_buf) == ARCA_STATUS_OK,
        "arca_runtime_chart_projection"
    );
    CHECK(proj_buf.ptr != NULL && proj_buf.len > 0u, "chart projection non-empty");
    arca_buffer_free(&proj_buf);

    /* Transaction lifecycle, delete_text, and selective undo */
    uint64_t tx_handle = 0u;
    CHECK(
        arca_runtime_begin_transaction(rt_a, 1u, &tx_handle) == ARCA_STATUS_OK,
        "arca_runtime_begin_transaction"
    );
    ArcaCommand cmd_insert;
    memset(&cmd_insert, 0, sizeof(cmd_insert));
    cmd_insert.kind = ARCA_COMMAND_INSERT_TEXT;
    cmd_insert.primary_id = block_text_id;
    cmd_insert.start_index = 0u;
    cmd_insert.str1_ptr = (const uint8_t *)"heading";
    cmd_insert.str1_len = 7u;

    ArcaByteBuffer step_patches;
    memset(&step_patches, 0, sizeof(step_patches));
    CHECK(
        arca_runtime_execute_command(rt_a, tx_handle, &cmd_insert, &step_patches) ==
            ARCA_STATUS_OK,
        "arca_runtime_execute_command"
    );
    CHECK(step_patches.len > 0u, "step_patches non-empty");
    arca_buffer_free(&step_patches);

    ArcaCommitResult tx_commit;
    memset(&tx_commit, 0, sizeof(tx_commit));
    CHECK(
        arca_runtime_commit_transaction(rt_a, tx_handle, &tx_commit) == ARCA_STATUS_OK,
        "arca_runtime_commit_transaction"
    );

    ArcaCommitResult undo_commit;
    memset(&undo_commit, 0, sizeof(undo_commit));
    CHECK(
        arca_runtime_undo_change(rt_a, tx_commit.change_id, &undo_commit) ==
            ARCA_STATUS_OK,
        "arca_runtime_undo_change"
    );
    arca_commit_result_free(&tx_commit);
    arca_commit_result_free(&undo_commit);

    uint64_t abort_tx = 0u;
    CHECK(
        arca_runtime_begin_transaction(rt_a, 1u, &abort_tx) == ARCA_STATUS_OK,
        "begin abort_tx"
    );
    CHECK(
        arca_runtime_abort_transaction(rt_a, abort_tx) == ARCA_STATUS_OK,
        "arca_runtime_abort_transaction"
    );

    CHECK(
        arca_runtime_delete_text(rt_a, text_id, 0u, 5u, &mark_commit) == ARCA_STATUS_OK,
        "arca_runtime_delete_text"
    );
    arca_commit_result_free(&mark_commit);

    /* 11b. native-abi 1.2 session undo/redo (RM7a): text deletion, mark, component creation, and
     * field entries undo and redo as local changes that a peer replica converges on. */
    {
        ArcaRuntime *ur = NULL;
        ArcaRuntime *ur_peer = NULL;
        ArcaId16 ur_text;
        ArcaCommitResult ur_commit;
        ArcaHash32 ur_hash;
        ArcaHash32 ur_peer_hash;
        uint8_t ur_create[256];
        size_t ur_create_len = 0u;
        uint8_t ur_set_field[40];
        size_t ur_set_field_len = 0u;
        uint8_t ur_performed = 9u;
        int ur_step;
        static const uint8_t bold_true[] = {0xf5u};
        memset(&ur_commit, 0, sizeof(ur_commit));
        CHECK(arca_runtime_new(doc_id, scope_id, make_id(0x5au), &ur) == ARCA_STATUS_OK, "undo rt new");
        CHECK(
            arca_runtime_new(doc_id, scope_id, make_id(0x5bu), &ur_peer) == ARCA_STATUS_OK,
            "undo peer new"
        );
        CHECK(session_flags(ur, 0u, 0u), "a fresh runtime has nothing to undo or redo");
        CHECK(replay_session(ur, ur_peer, 0, 0u, 0xffu), "an empty undo reports performed 0");
        CHECK(replay_session(ur, ur_peer, 1, 0u, 0xffu), "an empty redo reports performed 0");
        CHECK(
            arca_runtime_undo(ur, NULL, &ur_commit) == ARCA_STATUS_NULL_POINTER,
            "undo refuses a null performed flag"
        );
        CHECK(
            arca_runtime_redo(ur, &ur_performed, NULL) == ARCA_STATUS_NULL_POINTER,
            "redo refuses a null result"
        );
        CHECK(arca_runtime_can_undo(ur, NULL) == ARCA_STATUS_NULL_POINTER, "can_undo refuses a null flag");
        CHECK(
            arca_runtime_close_undo_group(NULL) == ARCA_STATUS_NULL_POINTER,
            "close_undo_group refuses a null runtime"
        );

        CHECK(commit_root_text_with(ur, "hello world", &ur_text, &ur_commit), "undo root text");
        CHECK(forward_commit(ur_peer, &ur_commit), "peer applies the root text");
        arca_commit_result_free(&ur_commit);
        CHECK(arca_runtime_close_undo_group(ur) == ARCA_STATUS_OK, "close group after root text");

        CHECK(arca_runtime_delete_text(ur, ur_text, 0u, 6u, &ur_commit) == ARCA_STATUS_OK, "delete hello");
        CHECK(forward_commit(ur_peer, &ur_commit), "peer applies the deletion");
        arca_commit_result_free(&ur_commit);
        CHECK(arca_runtime_close_undo_group(ur) == ARCA_STATUS_OK, "close group after deletion");

        CHECK(
            arca_runtime_set_mark(
                ur, ur_text, 0u, 5u, (const uint8_t *)"core.bold", 9u, bold_true, 1u,
                ARCA_MARK_BOUNDARY_EXPANDING, &ur_commit
            ) == ARCA_STATUS_OK,
            "bold world"
        );
        CHECK(forward_commit(ur_peer, &ur_commit), "peer applies the mark");
        arca_commit_result_free(&ur_commit);
        CHECK(arca_runtime_close_undo_group(ur) == ARCA_STATUS_OK, "close group after mark");

        CHECK(
            parse_hex_bytes(getenv("ARCA_HOST_CREATE_COMPONENT_HEX"), ur_create, sizeof(ur_create), &ur_create_len),
            "ARCA_HOST_CREATE_COMPONENT_HEX names the golden host command"
        );
        /* One undoable transaction creates the heading and attaches it at the scope root:
         * [9, [component, [0], [0], [1]]] (target root, between Start and End). An unattached
         * component is not visible, so only an attached creation is an undo entry. */
        {
            uint64_t ur_tx = 0u;
            ArcaByteBuffer ur_patches;
            ArcaByteBuffer ur_created;
            ArcaId16 ur_component;
            uint8_t ur_attach[32];
            size_t ur_attach_len = 0u;
            memset(&ur_patches, 0, sizeof(ur_patches));
            memset(&ur_created, 0, sizeof(ur_created));
            CHECK(arca_runtime_begin_transaction(ur, 1u, &ur_tx) == ARCA_STATUS_OK, "begin create+attach");
            CHECK(
                arca_runtime_execute_host_command(
                    ur, ur_tx, ur_create, (uint64_t)ur_create_len, &ur_patches, &ur_created
                ) == ARCA_STATUS_OK,
                "execute CreateComponent"
            );
            CHECK(created_entry(&ur_created, 0u, 0u, &ur_component), "the step reports the component");
            arca_buffer_free(&ur_patches);
            arca_buffer_free(&ur_created);
            ur_attach[ur_attach_len++] = 0x82u;
            ur_attach[ur_attach_len++] = 0x09u;
            ur_attach[ur_attach_len++] = 0x84u;
            ur_attach[ur_attach_len++] = 0x50u;
            memcpy(ur_attach + ur_attach_len, ur_component.bytes, 16u);
            ur_attach_len += 16u;
            ur_attach[ur_attach_len++] = 0x81u;
            ur_attach[ur_attach_len++] = 0x00u;
            ur_attach[ur_attach_len++] = 0x81u;
            ur_attach[ur_attach_len++] = 0x00u;
            ur_attach[ur_attach_len++] = 0x81u;
            ur_attach[ur_attach_len++] = 0x01u;
            CHECK(
                arca_runtime_execute_host_command(
                    ur, ur_tx, ur_attach, (uint64_t)ur_attach_len, &ur_patches, &ur_created
                ) == ARCA_STATUS_OK,
                "execute AttachComponent"
            );
            arca_buffer_free(&ur_patches);
            arca_buffer_free(&ur_created);
            CHECK(
                arca_runtime_commit_transaction(ur, ur_tx, &ur_commit) == ARCA_STATUS_OK,
                "commit create+attach"
            );
        }
        CHECK(forward_commit(ur_peer, &ur_commit), "peer applies the component creation");
        CHECK(ur_commit.created_cbor.len == 39u, "the heading reports its component and owned text");
        /* SetField (tag 7): [7, [component, "level", null, [1, 3]]]. */
        ur_set_field[ur_set_field_len++] = 0x82u;
        ur_set_field[ur_set_field_len++] = 0x07u;
        ur_set_field[ur_set_field_len++] = 0x84u;
        ur_set_field[ur_set_field_len++] = 0x50u;
        memcpy(ur_set_field + ur_set_field_len, ur_commit.created_cbor.ptr + 4u, 16u);
        ur_set_field_len += 16u;
        ur_set_field[ur_set_field_len++] = 0x65u;
        memcpy(ur_set_field + ur_set_field_len, "level", 5u);
        ur_set_field_len += 5u;
        ur_set_field[ur_set_field_len++] = 0xf6u;
        ur_set_field[ur_set_field_len++] = 0x82u;
        ur_set_field[ur_set_field_len++] = 0x01u;
        ur_set_field[ur_set_field_len++] = 0x03u;
        arca_commit_result_free(&ur_commit);
        CHECK(arca_runtime_close_undo_group(ur) == ARCA_STATUS_OK, "close group after creation");
        CHECK(
            arca_runtime_transact_host_command(
                ur, 1u, ur_set_field, (uint64_t)ur_set_field_len, &ur_commit
            ) == ARCA_STATUS_OK,
            "set the heading level"
        );
        CHECK(forward_commit(ur_peer, &ur_commit), "peer applies the field write");
        arca_commit_result_free(&ur_commit);
        CHECK(session_flags(ur, 1u, 0u), "four entries to undo and nothing to redo");

        CHECK(replay_session(ur, ur_peer, 0, 1u, 8u), "undo SetField reports ComponentChanged");
        CHECK(replay_session(ur, ur_peer, 0, 1u, 6u), "undo the attached creation reports ComponentRemoved");
        CHECK(replay_session(ur, ur_peer, 0, 1u, 2u), "undo SetMark reports MarksChanged");
        CHECK(visible_equals(ur, ur_text, "world"), "the mark undo keeps the text");
        CHECK(replay_session(ur, ur_peer, 0, 1u, 0u), "undo DeleteText reports TextInserted");
        CHECK(visible_equals(ur, ur_text, "hello world"), "the deletion undo restores hello");
        CHECK(session_flags(ur, 1u, 1u), "the root text remains undoable and four entries redo");
        for (ur_step = 0; ur_step < 4; ++ur_step) {
            CHECK(replay_session(ur, ur_peer, 1, 1u, 0xffu), "redo one entry");
        }
        CHECK(visible_equals(ur, ur_text, "world"), "redo replays the deletion");
        CHECK(session_flags(ur, 1u, 0u), "the redo stack is empty");
        CHECK(replay_session(ur, ur_peer, 1, 0u, 0xffu), "an exhausted redo reports performed 0");

        memset(&ur_hash, 0, sizeof(ur_hash));
        memset(&ur_peer_hash, 0, sizeof(ur_peer_hash));
        CHECK(arca_runtime_state_hash(ur, &ur_hash) == ARCA_STATUS_OK, "undo rt state hash");
        CHECK(arca_runtime_state_hash(ur_peer, &ur_peer_hash) == ARCA_STATUS_OK, "undo peer state hash");
        CHECK(memcmp(ur_hash.bytes, ur_peer_hash.bytes, 32u) == 0, "the peer converges on every replay");
        CHECK(arca_runtime_destroy(&ur_peer) == ARCA_STATUS_OK, "destroy undo peer");
        CHECK(arca_runtime_destroy(&ur) == ARCA_STATUS_OK, "destroy undo rt");
    }

    CHECK(arca_runtime_destroy(&rt_restored) == ARCA_STATUS_OK, "destroy rt_restored");
    CHECK(rt_restored == NULL, "rt_restored zeroed to NULL");
    CHECK(arca_runtime_destroy(&rt_restored) == ARCA_STATUS_OK, "idempotent destroy NULL");
    CHECK(arca_runtime_destroy(&rt_b) == ARCA_STATUS_OK, "destroy rt_b");
    CHECK(arca_runtime_destroy(&rt_a) == ARCA_STATUS_OK, "destroy rt_a");

    /* 12. F1 cross-language conformance vector checks (text-v1 + replication-v1) */
    {
        ArcaId16 zero_id = make_id(0x00u);
        ArcaId16 actor_1 = make_id(0x00u);
        actor_1.bytes[15] = 0x01u;
        ArcaId16 actor_a = make_id(0x00u);
        actor_a.bytes[15] = 0x0au;
        ArcaId16 actor_b = make_id(0x00u);
        actor_b.bytes[15] = 0x0bu;
        ArcaId16 actor_9 = make_id(0x00u);
        actor_9.bytes[15] = 0x09u;

        /* text-v1: concurrent-runs-same-gap */
        ArcaRuntime *f1_base = NULL;
        CHECK(
            arca_runtime_new(zero_id, zero_id, actor_1, &f1_base) == ARCA_STATUS_OK,
            "f1_base new"
        );

        uint8_t expected_empty_state_hash[32];
        uint8_t expected_empty_blob_hash[32];
        /* binary-v1-goldens.json `empty`: the harness passes the golden values through the
         * environment (RM4.4 run 6). The source holds no expected hash. */
        CHECK(
            parse_hex32(getenv("ARCA_EXPECTED_EMPTY_STATE_HASH"), expected_empty_state_hash),
            "ARCA_EXPECTED_EMPTY_STATE_HASH names the golden empty state hash"
        );
        CHECK(
            parse_hex32(getenv("ARCA_EXPECTED_EMPTY_BLOB_HASH"), expected_empty_blob_hash),
            "ARCA_EXPECTED_EMPTY_BLOB_HASH names the golden empty blob hash"
        );
        ArcaHash32 empty_hash;
        memset(&empty_hash, 0, sizeof(empty_hash));
        CHECK(arca_runtime_state_hash(f1_base, &empty_hash) == ARCA_STATUS_OK, "empty state_hash");
        CHECK(
            memcmp(empty_hash.bytes, expected_empty_state_hash, 32u) == 0,
            "empty runtime kernel state hash matches the golden"
        );
        ArcaSnapshotArtifact empty_snap;
        memset(&empty_snap, 0, sizeof(empty_snap));
        CHECK(arca_runtime_snapshot(f1_base, &empty_snap) == ARCA_STATUS_OK, "empty snapshot");
        CHECK(
            memcmp(empty_snap.snapshot_blob_hash.bytes, expected_empty_blob_hash, 32u) == 0 &&
                memcmp(empty_snap.kernel_state_hash.bytes, expected_empty_state_hash, 32u) == 0,
            "empty snapshot artifact hashes match the golden"
        );
        arca_snapshot_artifact_free(&empty_snap);

        /* The text of every abstract vector is the root text that the first change of the base
         * runtime creates (RT1): the same change writes "milk" into it. */
        ArcaId16 f1_text = make_id(0x00u);
        ArcaCommitResult f1_seed;
        CHECK(
            commit_root_text_with(f1_base, "milk", &f1_text, &f1_seed),
            "f1_base creates its root text and seeds it"
        );
        arca_commit_result_free(&f1_seed);

        ArcaSnapshotArtifact f1_snap;
        memset(&f1_snap, 0, sizeof(f1_snap));
        CHECK(arca_runtime_snapshot(f1_base, &f1_snap) == ARCA_STATUS_OK, "f1_base snapshot");

        ArcaRuntime *f1_br_a = NULL;
        ArcaRuntime *f1_br_b = NULL;
        CHECK(
            arca_runtime_from_snapshot(
                f1_snap.snapshot_blob_bytes.ptr,
                f1_snap.snapshot_blob_bytes.len,
                actor_a,
                &f1_br_a
            ) == ARCA_STATUS_OK,
            "f1_br_a from_snapshot"
        );
        CHECK(
            arca_runtime_from_snapshot(
                f1_snap.snapshot_blob_bytes.ptr,
                f1_snap.snapshot_blob_bytes.len,
                actor_b,
                &f1_br_b
            ) == ARCA_STATUS_OK,
            "f1_br_b from_snapshot"
        );

        ArcaCommitResult f1_ca;
        ArcaCommitResult f1_cb;
        memset(&f1_ca, 0, sizeof(f1_ca));
        memset(&f1_cb, 0, sizeof(f1_cb));
        CHECK(
            arca_runtime_insert_text(f1_br_a, f1_text, 4u, (const uint8_t *)" apples", 7u, &f1_ca) ==
                ARCA_STATUS_OK,
            "f1_br_a insert"
        );
        CHECK(
            arca_runtime_insert_text(f1_br_b, f1_text, 4u, (const uint8_t *)" oranges", 8u, &f1_cb) ==
                ARCA_STATUS_OK,
            "f1_br_b insert"
        );

        /* `concurrent-runs-same-gap` digest of the reference connector suite
         * (`run_connector_conformance_suite`). */
        uint8_t expected_same_gap_hash[32];
        CHECK(parse_hex32(getenv("ARCA_EXPECTED_SAME_GAP_HASH"), expected_same_gap_hash), "ARCA_EXPECTED_SAME_GAP_HASH names the golden value");

        for (int perm = 0; perm < 2; ++perm) {
            ArcaRuntime *f1_rep = NULL;
            CHECK(
                arca_runtime_from_snapshot(
                    f1_snap.snapshot_blob_bytes.ptr,
                    f1_snap.snapshot_blob_bytes.len,
                    actor_1,
                    &f1_rep
                ) == ARCA_STATUS_OK,
                "f1_rep from_snapshot"
            );
            const ArcaByteBuffer *first_ch = (perm == 0) ? &f1_ca.outbound_change : &f1_cb.outbound_change;
            const ArcaByteBuffer *second_ch = (perm == 0) ? &f1_cb.outbound_change : &f1_ca.outbound_change;
            ArcaApplyResult app1;
            ArcaApplyResult app2;
            memset(&app1, 0, sizeof(app1));
            memset(&app2, 0, sizeof(app2));
            CHECK(
                arca_runtime_apply_change(f1_rep, first_ch->ptr, first_ch->len, &app1) == ARCA_STATUS_OK,
                "f1_rep apply 1"
            );
            CHECK(
                arca_runtime_apply_change(f1_rep, second_ch->ptr, second_ch->len, &app2) == ARCA_STATUS_OK,
                "f1_rep apply 2"
            );
            CHECK(
                memcmp(app2.state_hash.bytes, expected_same_gap_hash, 32u) == 0,
                "concurrent-runs-same-gap canonical state hash matches"
            );
            ArcaByteBuffer vis;
            memset(&vis, 0, sizeof(vis));
            CHECK(arca_runtime_visible_text(f1_rep, f1_text, &vis) == ARCA_STATUS_OK, "f1_rep visible_text");
            CHECK(
                vis.len == 19u && memcmp(vis.ptr, "milk apples oranges", 19u) == 0,
                "concurrent-runs-same-gap visible text matches"
            );
            arca_buffer_free(&vis);
            arca_apply_result_free(&app1);
            arca_apply_result_free(&app2);
            CHECK(arca_runtime_destroy(&f1_rep) == ARCA_STATUS_OK, "destroy f1_rep");
        }

        arca_commit_result_free(&f1_ca);
        arca_commit_result_free(&f1_cb);
        arca_snapshot_artifact_free(&f1_snap);
        CHECK(arca_runtime_destroy(&f1_br_a) == ARCA_STATUS_OK, "destroy f1_br_a");
        CHECK(arca_runtime_destroy(&f1_br_b) == ARCA_STATUS_OK, "destroy f1_br_b");
        CHECK(arca_runtime_destroy(&f1_base) == ARCA_STATUS_OK, "destroy f1_base");

        /* replication-v1: child-before-parent */
        ArcaRuntime *cbp_author = NULL;
        ArcaRuntime *cbp_rep = NULL;
        CHECK(
            arca_runtime_new(zero_id, zero_id, actor_1, &cbp_author) == ARCA_STATUS_OK,
            "cbp_author new"
        );
        CHECK(
            arca_runtime_new(zero_id, zero_id, actor_9, &cbp_rep) == ARCA_STATUS_OK,
            "cbp_rep new"
        );
        ArcaId16 cbp_text = make_id(0x00u);
        ArcaCommitResult cbp_c1;
        ArcaCommitResult cbp_c2;
        memset(&cbp_c2, 0, sizeof(cbp_c2));
        /* The first change of the author creates the root text, so the second change depends on
         * the creation and the replica buffers it until the first change arrives. */
        CHECK(
            commit_root_text_with(cbp_author, "a1", &cbp_text, &cbp_c1),
            "cbp_c1 creates the root text"
        );
        CHECK(
            arca_runtime_insert_text(cbp_author, cbp_text, 2u, (const uint8_t *)"a2", 2u, &cbp_c2) ==
                ARCA_STATUS_OK,
            "cbp_c2"
        );
        ArcaApplyResult cbp_r1;
        ArcaApplyResult cbp_r2;
        memset(&cbp_r1, 0, sizeof(cbp_r1));
        memset(&cbp_r2, 0, sizeof(cbp_r2));
        CHECK(
            arca_runtime_apply_change(
                cbp_rep,
                cbp_c2.outbound_change.ptr,
                cbp_c2.outbound_change.len,
                &cbp_r1
            ) == ARCA_STATUS_OK,
            "cbp child first"
        );
        CHECK(cbp_r1.accepted_changes == 0u && cbp_r1.pending_changes == 1u, "cbp buffered");
        CHECK(
            arca_runtime_apply_change(
                cbp_rep,
                cbp_c1.outbound_change.ptr,
                cbp_c1.outbound_change.len,
                &cbp_r2
            ) == ARCA_STATUS_OK,
            "cbp parent second"
        );
        CHECK(cbp_r2.accepted_changes == 2u && cbp_r2.pending_changes == 0u, "cbp drained");
        /* `child-before-parent` digest of the reference connector suite. */
        uint8_t expected_cbp_hash[32];
        CHECK(parse_hex32(getenv("ARCA_EXPECTED_CHILD_BEFORE_PARENT_HASH"), expected_cbp_hash), "ARCA_EXPECTED_CHILD_BEFORE_PARENT_HASH names the golden value");
        CHECK(
            memcmp(cbp_r2.state_hash.bytes, expected_cbp_hash, 32u) == 0,
            "child-before-parent canonical state hash matches"
        );
        arca_commit_result_free(&cbp_c1);
        arca_commit_result_free(&cbp_c2);
        arca_apply_result_free(&cbp_r1);
        arca_apply_result_free(&cbp_r2);
        CHECK(arca_runtime_destroy(&cbp_author) == ARCA_STATUS_OK, "destroy cbp_author");
        CHECK(arca_runtime_destroy(&cbp_rep) == ARCA_STATUS_OK, "destroy cbp_rep");
    }


    /* 13. Generic write surface (RM4.5 R4): host commands as canonical CBOR, created identities in
     * every commit result, and the state-profile accessor. */
    {
        ArcaRuntime *hc_rt = NULL;
        ArcaCommitResult hc_commit;
        /* InsertText "hi" at index 0: the identity bytes (4 to 19) name the root text below. */
        uint8_t insert_hi[] = {0x82, 0x01, 0x83, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                               0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62,
                               'h',  'i'};
        ArcaId16 hc_text = make_id(0x00u);
        CHECK(
            arca_runtime_new(make_id(0u), make_id(0u), make_id(0x0du), &hc_rt) == ARCA_STATUS_OK,
            "host command runtime"
        );

        /* A text exists only after CreateRootText: a write to a text that nobody created is an
         * invalid range, and the root text is created by the host command and read back. */
        memcpy(insert_hi + 4u, make_id(0x11u).bytes, 16u);
        memset(&hc_commit, 0, sizeof(hc_commit));
        CHECK(
            arca_runtime_transact_host_command(
                hc_rt, 1u, insert_hi, (uint64_t)sizeof(insert_hi), &hc_commit
            ) == ARCA_STATUS_INVALID_RANGE,
            "a host-chosen text identity is not a text: no implicit creation"
        );
        CHECK(
            hc_commit.created_cbor.ptr == NULL && hc_commit.outbound_change.ptr == NULL,
            "the refused write leaves the commit result zeroed"
        );
        CHECK(create_root_text(hc_rt, &hc_text, &hc_commit), "transact_host_command CreateRootText");
        CHECK(
            hc_commit.created_cbor.ptr[0] == 0x81u && hc_commit.created_cbor.ptr[1] == 0x82u &&
                hc_commit.created_cbor.ptr[2] == 0x03u && hc_commit.created_cbor.ptr[3] == 0x50u,
            "created list is [[3, root text]]"
        );
        arca_commit_result_free(&hc_commit);
        memcpy(insert_hi + 4u, hc_text.bytes, 16u);

        /* A step command committed as one change; nothing was created, so the list is 0x80. */
        memset(&hc_commit, 0, sizeof(hc_commit));
        CHECK(
            arca_runtime_transact_host_command(
                hc_rt, 1u, insert_hi, (uint64_t)sizeof(insert_hi), &hc_commit
            ) == ARCA_STATUS_OK,
            "transact_host_command InsertText"
        );
        CHECK(hc_commit.outbound_change.len > 0u, "host commit has an outbound change");
        CHECK(
            hc_commit.created_cbor.ptr != NULL && hc_commit.created_cbor.len == 1u &&
                hc_commit.created_cbor.ptr[0] == 0x80u,
            "a commit that creates nothing reports the empty created list"
        );
        arca_commit_result_free(&hc_commit);
        CHECK(
            hc_commit.created_cbor.ptr == NULL && hc_commit.created_cbor.owner == NULL,
            "arca_commit_result_free releases created_cbor"
        );
        {
            ArcaByteBuffer text;
            memset(&text, 0, sizeof(text));
            CHECK(
                arca_runtime_visible_text(hc_rt, hc_text, &text) == ARCA_STATUS_OK &&
                    text.len == 2u && memcmp(text.ptr, "hi", 2u) == 0,
                "host InsertText is visible"
            );
            arca_buffer_free(&text);
        }

        /* A creating command reports [component, owned text]: 0x82 0x82 0x00 0x50 <16> 0x82 0x01
         * 0x50 <16>. The owned text is then written by identity. */
        {
            uint8_t create[512];
            size_t create_len = 0u;
            uint8_t component[16];
            uint8_t owned_text[16];
            uint8_t insert_title[24];
            ArcaByteBuffer text;
            CHECK(
                parse_hex_bytes(getenv("ARCA_HOST_CREATE_COMPONENT_HEX"), create, sizeof(create), &create_len),
                "ARCA_HOST_CREATE_COMPONENT_HEX names the golden host command"
            );
            memset(&hc_commit, 0, sizeof(hc_commit));
            CHECK(
                arca_runtime_transact_host_command(
                    hc_rt, 1u, create, (uint64_t)create_len, &hc_commit
                ) == ARCA_STATUS_OK,
                "transact_host_command CreateComponent"
            );
            CHECK(hc_commit.created_cbor.len == 39u, "component and owned text are 39 bytes");
            CHECK(
                hc_commit.created_cbor.ptr[0] == 0x82u && hc_commit.created_cbor.ptr[1] == 0x82u &&
                    hc_commit.created_cbor.ptr[2] == 0x00u && hc_commit.created_cbor.ptr[3] == 0x50u &&
                    hc_commit.created_cbor.ptr[20] == 0x82u && hc_commit.created_cbor.ptr[21] == 0x01u &&
                    hc_commit.created_cbor.ptr[22] == 0x50u,
                "created list is [[0, component], [1, text]]"
            );
            memcpy(component, hc_commit.created_cbor.ptr + 4u, 16u);
            memcpy(owned_text, hc_commit.created_cbor.ptr + 23u, 16u);
            CHECK(memcmp(component, owned_text, 16u) != 0, "component and text identities differ");
            arca_commit_result_free(&hc_commit);

            /* InsertText "Title" into the created text. */
            insert_title[0] = 0x82u;
            insert_title[1] = 0x01u;
            insert_title[2] = 0x83u;
            insert_title[3] = 0x50u;
            memcpy(insert_title + 4u, owned_text, 16u);
            insert_title[20] = 0x00u;
            insert_title[21] = 0x62u;
            memcpy(insert_title + 22u, "Ti", 2u);
            memset(&hc_commit, 0, sizeof(hc_commit));
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 1u, insert_title, 24u, &hc_commit) ==
                    ARCA_STATUS_OK,
                "host InsertText into the created text"
            );
            arca_commit_result_free(&hc_commit);
            memset(&text, 0, sizeof(text));
            {
                ArcaId16 text_id;
                memcpy(text_id.bytes, owned_text, 16u);
                CHECK(
                    arca_runtime_visible_text(hc_rt, text_id, &text) == ARCA_STATUS_OK &&
                        text.len == 2u && memcmp(text.ptr, "Ti", 2u) == 0,
                    "the created text holds what the host wrote"
                );
            }
            arca_buffer_free(&text);
        }

        /* A step inside an open transaction returns patches and the created list; a batch is not a
         * step. */
        {
            uint64_t handle = 0u;
            ArcaByteBuffer patches;
            ArcaByteBuffer created;
            uint8_t batch[sizeof(insert_hi) + 4u];
            uint8_t insert_ab[sizeof(insert_hi)];
            ArcaId16 second_text = make_id(0x00u);
            memset(&patches, 0, sizeof(patches));
            memset(&created, 0, sizeof(created));
            /* A second root text of the same actor is its own creation with its own identity. */
            CHECK(create_root_text(hc_rt, &second_text, NULL), "second CreateRootText");
            CHECK(memcmp(second_text.bytes, hc_text.bytes, 16u) != 0, "root text identities differ");
            memcpy(insert_ab, insert_hi, sizeof(insert_hi));
            insert_ab[sizeof(insert_ab) - 2u] = 'a';
            insert_ab[sizeof(insert_ab) - 1u] = 'b';
            memcpy(insert_ab + 4u, second_text.bytes, 16u);
            CHECK(arca_runtime_begin_transaction(hc_rt, 1u, &handle) == ARCA_STATUS_OK, "begin");
            CHECK(
                arca_runtime_execute_host_command(
                    hc_rt, handle, insert_ab, (uint64_t)sizeof(insert_ab), &patches, &created
                ) == ARCA_STATUS_OK,
                "execute_host_command"
            );
            CHECK(patches.len > 1u && created.len == 1u && created.ptr[0] == 0x80u, "step results");
            arca_buffer_free(&patches);
            arca_buffer_free(&created);
            batch[0] = 0x82u;
            batch[1] = 0x0eu;
            batch[2] = 0x81u;
            memcpy(batch + 3u, insert_ab, sizeof(insert_ab));
            CHECK(
                arca_runtime_execute_host_command(
                    hc_rt, handle, batch, (uint64_t)(sizeof(insert_ab) + 3u), &patches, &created
                ) == ARCA_STATUS_STRUCTURAL_ERROR,
                "a batch is not a step"
            );
            CHECK(patches.ptr == NULL && created.ptr == NULL, "failed step leaves the outputs empty");
            memset(&hc_commit, 0, sizeof(hc_commit));
            CHECK(
                arca_runtime_commit_transaction(hc_rt, handle, &hc_commit) == ARCA_STATUS_OK,
                "commit after a host step"
            );
            CHECK(
                hc_commit.created_cbor.len == 1u && hc_commit.created_cbor.ptr[0] == 0x80u,
                "the commit of a transaction reports its created list"
            );
            arca_commit_result_free(&hc_commit);
            /* One atomic batch: tag 14 with one step command, inserting "ab" at index 2 of the
             * second root text. */
            insert_ab[20u] = 0x02u;
            batch[0] = 0x82u;
            batch[1] = 0x0eu;
            batch[2] = 0x81u;
            memcpy(batch + 3u, insert_ab, sizeof(insert_ab));
            memset(&hc_commit, 0, sizeof(hc_commit));
            CHECK(
                arca_runtime_transact_host_command(
                    hc_rt, 1u, batch, (uint64_t)(sizeof(insert_ab) + 3u), &hc_commit
                ) == ARCA_STATUS_OK,
                "transact_host_command accepts a batch"
            );
            arca_commit_result_free(&hc_commit);
        }

        /* Failures map through the existing status codes and leave the output zeroed. */
        {
            uint8_t not_cbor[] = {0xffu};
            uint8_t unknown_tag[] = {0x82u, 0x10u, 0x80u};
            memset(&hc_commit, 0xa5, sizeof(hc_commit));
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 1u, not_cbor, 1u, &hc_commit) ==
                    ARCA_STATUS_CODEC_ERROR,
                "malformed CBOR is a codec error"
            );
            CHECK(
                hc_commit.created_cbor.ptr == NULL && hc_commit.outbound_change.ptr == NULL,
                "a failed host command zeroes the commit result"
            );
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 1u, unknown_tag, 3u, &hc_commit) ==
                    ARCA_STATUS_STRUCTURAL_ERROR,
                "an unknown tag is a structural error"
            );
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 2u, insert_hi, (uint64_t)sizeof(insert_hi), &hc_commit) ==
                    ARCA_STATUS_INVALID_ARGUMENT,
                "undoable above 1 is an invalid argument"
            );
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 1u, NULL, 5u, &hc_commit) ==
                    ARCA_STATUS_NULL_POINTER,
                "a NULL command with a length above zero"
            );
            CHECK(
                arca_runtime_transact_host_command(hc_rt, 1u, insert_hi, (uint64_t)sizeof(insert_hi), NULL) ==
                    ARCA_STATUS_NULL_POINTER,
                "a NULL commit result"
            );
        }

        /* The state-profile accessor: the executed set as a canonical sorted array. */
        {
            static const uint8_t expected[] = {
                0x83, 0x6f, 'c', 'o', 'r', 'e', '.', 'd', 'a', 't', 'a', 's', 'e', 't', '.', 'v', '3',
                0x74, 'c', 'o', 'r', 'e', '.', 'd', 'e', 'r', 'i', 'v', 'e', 'd', '-', 'v', 'i', 'e',
                'w', '.', 'v', '1', 0x6f, 'c', 'o', 'r', 'e', '.', 'g', 'e', 'n', 'e', 'r', 'i', 'c',
                '.', 'v', '1'};
            ArcaByteBuffer profiles;
            memset(&profiles, 0, sizeof(profiles));
            CHECK(arca_runtime_state_profiles(hc_rt, &profiles) == ARCA_STATUS_OK, "state profiles");
            CHECK(
                profiles.len == sizeof(expected) && memcmp(profiles.ptr, expected, sizeof(expected)) == 0,
                "the executed state-profile set"
            );
            arca_buffer_free(&profiles);
            CHECK(arca_runtime_state_profiles(NULL, &profiles) == ARCA_STATUS_NULL_POINTER, "NULL runtime");
            CHECK(arca_runtime_state_profiles(hc_rt, NULL) == ARCA_STATUS_NULL_POINTER, "NULL output");
        }
        /* The registry-keys accessor: the keys of the effective registry as a canonical sorted
         * list. The official registry holds the 24 definitions of ADR-0023 decision 1, so the list
         * is an array of 24 (head 0x98 0x18). */
        {
            ArcaByteBuffer keys;
            uint8_t hash[32];
            memset(&keys, 0, sizeof(keys));
            CHECK(arca_runtime_registry_keys(hc_rt, &keys) == ARCA_STATUS_OK, "registry keys");
            CHECK(
                keys.ptr != NULL && keys.len > 1u && keys.ptr[0] == 0x98u && keys.ptr[1] == 24u,
                "the 24 official definitions"
            );
            CHECK(find_definition_hash(&keys, "core.paragraph", hash), "core.paragraph is listed");
            CHECK(!find_definition_hash(&keys, "core.paragraph.missing", hash), "an unknown key is absent");
            arca_buffer_free(&keys);
            CHECK(keys.ptr == NULL && keys.owner == NULL, "arca_buffer_free releases the keys");
            CHECK(arca_runtime_registry_keys(NULL, &keys) == ARCA_STATUS_NULL_POINTER, "NULL runtime");
            CHECK(arca_runtime_registry_keys(hc_rt, NULL) == ARCA_STATUS_NULL_POINTER, "NULL output");
        }
        /* The read entry: the query [6] (root texts) and its view, a canonical CBOR array. */
        {
            static const uint8_t root_texts_query[2] = {0x81u, 0x06u};
            static const uint8_t unknown_query[2] = {0x81u, 0x07u};
            ArcaByteBuffer view;
            memset(&view, 0, sizeof(view));
            CHECK(
                arca_runtime_read(hc_rt, root_texts_query, 2u, &view) == ARCA_STATUS_OK,
                "read the root texts"
            );
            CHECK(view.ptr != NULL && view.len >= 1u && (view.ptr[0] & 0xe0u) == 0x80u, "the view is an array");
            arca_buffer_free(&view);
            CHECK(view.ptr == NULL && view.owner == NULL, "arca_buffer_free releases the view");
            CHECK(
                arca_runtime_read(hc_rt, unknown_query, 2u, &view) != ARCA_STATUS_OK,
                "an unknown read query is refused"
            );
            CHECK(view.ptr == NULL, "a refused read leaves an empty buffer");
            CHECK(arca_runtime_read(NULL, root_texts_query, 2u, &view) == ARCA_STATUS_NULL_POINTER, "NULL runtime");
            CHECK(arca_runtime_read(hc_rt, root_texts_query, 2u, NULL) == ARCA_STATUS_NULL_POINTER, "NULL output");
        }
        /* Concurrent non-exclusive reads across 4 POSIX threads on the same const ArcaRuntime*. */
        {
            ArcaHash32 expected_hc_hash;
            ReaderBarrier barrier;
            ConcurrentReaderCtx ctx[4];
            pthread_t threads[4];
            size_t t;
            memset(&expected_hc_hash, 0, sizeof(expected_hc_hash));
            CHECK(arca_runtime_state_hash(hc_rt, &expected_hc_hash) == ARCA_STATUS_OK, "hc_rt state_hash");
            reader_barrier_init(&barrier, 4u);
            for (t = 0u; t < 4u; ++t) {
                ctx[t].runtime = hc_rt;
                ctx[t].text_id = hc_text;
                ctx[t].expected_hash = expected_hc_hash;
                ctx[t].barrier = &barrier;
                ctx[t].failed = 0;
                CHECK(
                    pthread_create(&threads[t], NULL, concurrent_reader_worker, &ctx[t]) == 0,
                    "pthread_create reader"
                );
            }
            for (t = 0u; t < 4u; ++t) {
                pthread_join(threads[t], NULL);
            }
            reader_barrier_destroy(&barrier);
            for (t = 0u; t < 4u; ++t) {
                CHECK(ctx[t].failed == 0, "concurrent const ArcaRuntime* reads must never fail with HANDLE_BUSY");
            }
        }
        CHECK(arca_runtime_destroy(&hc_rt) == ARCA_STATUS_OK, "destroy host command runtime");
    }

    /* 14. Native ABI v1.1: identity accessors, ArcaByteSlice batch apply, R0 ProjectionCursor,
     * arca_runtime_projection_snapshot, arca_runtime_transact_projected_host_command,
     * arca_runtime_apply_changes_projected, and arca_validate_patch_batch. */
    {
        ArcaId16 v11_doc = make_id(0x31u);
        ArcaId16 v11_scope = make_id(0x32u);
        ArcaId16 v11_actor_a = make_id(0x33u);
        ArcaId16 v11_actor_b = make_id(0x34u);
        ArcaId16 v11_actor_c = make_id(0x35u);
        ArcaRuntime *v11_a = NULL;
        ArcaRuntime *v11_b = NULL;
        ArcaRuntime *v11_restored = NULL;
        ArcaId16 got_id;
        ArcaProjectionCursor cur_a;
        ArcaProjectionCursor cur_b;
        ArcaProjectionCursor next_cur;
        ArcaProjectionCursor snap_cur;
        ArcaSnapshotArtifact snap_art;
        ArcaCommitResult c1;
        ArcaCommitResult c2;
        ArcaByteBuffer b1;
        ArcaByteBuffer b2;
        ArcaByteBuffer apply_batch;
        ArcaApplyResult app;
        ArcaErrorDetail err;
        ArcaId16 root_text = make_id(0u);
        uint8_t disp = 99u;
        static const uint8_t create_root_cmd[3] = {0x82u, 0x0fu, 0x80u};
        uint8_t insert_cmd[25];

        CHECK(ARCA_PATCH_BATCH_VERSION_V1 == 1u, "ARCA_PATCH_BATCH_VERSION_V1 == 1");
        CHECK(ARCA_BATCH_DISPOSITION_IGNORED_OLD == 0u, "ARCA_BATCH_DISPOSITION_IGNORED_OLD == 0");
        CHECK(ARCA_BATCH_DISPOSITION_APPLY == 1u, "ARCA_BATCH_DISPOSITION_APPLY == 1");
        CHECK(sizeof(ArcaByteSlice) == 16u, "sizeof(ArcaByteSlice) == 16");
        CHECK(sizeof(ArcaProjectionCursor) == 24u, "sizeof(ArcaProjectionCursor) == 24");

        CHECK(arca_runtime_new(v11_doc, v11_scope, v11_actor_a, &v11_a) == ARCA_STATUS_OK, "v11_a new");
        CHECK(arca_runtime_new(v11_doc, v11_scope, v11_actor_b, &v11_b) == ARCA_STATUS_OK, "v11_b new");

        memset(&got_id, 0xa5, sizeof(got_id));
        CHECK(arca_runtime_document_id(NULL, &got_id) == ARCA_STATUS_NULL_POINTER, "document_id NULL rt");
        CHECK(memcmp(got_id.bytes, make_id(0u).bytes, 16u) == 0, "document_id zeroed on error");
        CHECK(arca_runtime_document_id(v11_a, &got_id) == ARCA_STATUS_OK && memcmp(got_id.bytes, v11_doc.bytes, 16u) == 0, "document_id matches");
        CHECK(arca_runtime_scope_id(v11_a, &got_id) == ARCA_STATUS_OK && memcmp(got_id.bytes, v11_scope.bytes, 16u) == 0, "scope_id matches");
        CHECK(arca_runtime_actor_id(v11_a, &got_id) == ARCA_STATUS_OK && memcmp(got_id.bytes, v11_actor_a.bytes, 16u) == 0, "actor_id matches");

        memset(&cur_a, 0, sizeof(cur_a));
        memset(&cur_b, 0, sizeof(cur_b));
        CHECK(arca_runtime_projection_cursor(v11_a, &cur_a) == ARCA_STATUS_OK, "projection_cursor a");
        CHECK(arca_runtime_projection_cursor(v11_b, &cur_b) == ARCA_STATUS_OK, "projection_cursor b");
        CHECK(memcmp(cur_a.instance_id.bytes, make_id(0u).bytes, 16u) != 0, "cur_a non-zero instance");
        CHECK(memcmp(cur_a.instance_id.bytes, cur_b.instance_id.bytes, 16u) != 0, "distinct instances");
        CHECK(cur_a.revision == 0u && cur_b.revision == 0u, "initial revision 0");

        /* Foreign instance and stale revision on arca_runtime_transact_projected_host_command */
        memset(&c1, 0, sizeof(c1));
        memset(&b1, 0, sizeof(b1));
        CHECK(
            arca_runtime_transact_projected_host_command(
                v11_a, cur_b, 1u, create_root_cmd, 3u, &c1, &b1
            ) == ARCA_STATUS_REVISION_MISMATCH,
            "foreign instance rejected"
        );
        memset(&err, 0, sizeof(err));
        CHECK(arca_runtime_last_error(v11_a, &err) == ARCA_STATUS_OK &&
              err.subcode == ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH,
              "foreign instance subcode == 2");

        {
            ArcaProjectionCursor bad_rev = cur_a;
            bad_rev.revision = 9u;
            CHECK(
                arca_runtime_transact_projected_host_command(
                    v11_a, bad_rev, 1u, create_root_cmd, 3u, &c1, &b1
                ) == ARCA_STATUS_REVISION_MISMATCH,
                "stale/future revision rejected"
            );
            CHECK(arca_runtime_last_error(v11_a, &err) == ARCA_STATUS_OK &&
                  err.subcode == ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION &&
                  err.primary_value == 9u && err.secondary_value == 0u,
                  "stale revision subcode == 1 with expected/actual");
        }

        /* Commit #1 via arca_runtime_transact_projected_host_command */
        CHECK(
            arca_runtime_transact_projected_host_command(
                v11_a, cur_a, 1u, create_root_cmd, 3u, &c1, &b1
            ) == ARCA_STATUS_OK,
            "transact_projected_host_command #1"
        );
        CHECK(created_entry(&c1.created_cbor, 0u, 3u, &root_text), "created root text");
        memset(&next_cur, 0, sizeof(next_cur));
        CHECK(
            arca_validate_patch_batch(cur_a, b1.ptr, b1.len, &next_cur, &disp) == ARCA_STATUS_OK &&
            disp == ARCA_BATCH_DISPOSITION_APPLY && next_cur.revision == 1u,
            "validate_patch_batch Apply 0->1"
        );
        CHECK(
            arca_validate_patch_batch(next_cur, b1.ptr, b1.len, &next_cur, &disp) == ARCA_STATUS_OK &&
            disp == ARCA_BATCH_DISPOSITION_IGNORED_OLD && next_cur.revision == 1u,
            "validate_patch_batch IgnoredOld at 1"
        );

        /* Commit #2: InsertText "v11" at index 0 */
        insert_cmd[0] = 0x82u;
        insert_cmd[1] = 0x01u;
        insert_cmd[2] = 0x83u;
        insert_cmd[3] = 0x50u;
        memcpy(insert_cmd + 4u, root_text.bytes, 16u);
        insert_cmd[20] = 0x00u;
        insert_cmd[21] = 0x63u;
        memcpy(insert_cmd + 22u, "v11", 3u);
        memset(&c2, 0, sizeof(c2));
        memset(&b2, 0, sizeof(b2));
        CHECK(
            arca_runtime_transact_projected_host_command(
                v11_a, next_cur, 1u, insert_cmd, (uint64_t)sizeof(insert_cmd), &c2, &b2
            ) == ARCA_STATUS_OK,
            "transact_projected_host_command #2"
        );

        /* Gap check on arca_validate_patch_batch: cur_a (0) with b2 (1->2) -> SequenceMismatch (6) */
        CHECK(
            arca_validate_patch_batch(cur_a, b2.ptr, b2.len, &next_cur, &disp) ==
                ARCA_STATUS_REVISION_MISMATCH,
            "sequence gap rejected"
        );
        CHECK(arca_last_thread_error(&err) == ARCA_STATUS_OK &&
              err.subcode == ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH,
              "sequence gap subcode == 6");

        /* Atomic projection snapshot recovery & restored identity verification */
        memset(&snap_cur, 0, sizeof(snap_cur));
        memset(&snap_art, 0, sizeof(snap_art));
        CHECK(
            arca_runtime_projection_snapshot(v11_a, &snap_cur, &snap_art) == ARCA_STATUS_OK &&
            snap_cur.revision == 2u &&
            memcmp(snap_art.kernel_state_hash.bytes, c2.state_hash.bytes, 32u) == 0,
            "projection_snapshot atomic cursor+snapshot"
        );
        CHECK(
            arca_runtime_from_snapshot(
                snap_art.snapshot_blob_bytes.ptr,
                snap_art.snapshot_blob_bytes.len,
                v11_actor_c,
                &v11_restored
            ) == ARCA_STATUS_OK,
            "restore v11_restored"
        );
        CHECK(arca_runtime_document_id(v11_restored, &got_id) == ARCA_STATUS_OK &&
              memcmp(got_id.bytes, v11_doc.bytes, 16u) == 0, "restored document_id");
        CHECK(arca_runtime_scope_id(v11_restored, &got_id) == ARCA_STATUS_OK &&
              memcmp(got_id.bytes, v11_scope.bytes, 16u) == 0, "restored scope_id");
        CHECK(arca_runtime_actor_id(v11_restored, &got_id) == ARCA_STATUS_OK &&
              memcmp(got_id.bytes, v11_actor_c.bytes, 16u) == 0, "restored actor_id");
        arca_snapshot_artifact_free(&snap_art);
        CHECK(arca_runtime_destroy(&v11_restored) == ARCA_STATUS_OK, "destroy v11_restored");

        /* Batch apply on v11_b: empty NULL ok, bad slice fails closed, out-of-order [c2, c1] applies atomically */
        memset(&app, 0, sizeof(app));
        CHECK(arca_runtime_apply_changes(v11_b, NULL, 0u, &app) == ARCA_STATUS_OK &&
              app.accepted_changes == 0u, "apply_changes empty NULL");
        arca_apply_result_free(&app);
        {
            ArcaByteSlice bad_slices[2];
            bad_slices[0].ptr = c1.outbound_change.ptr;
            bad_slices[0].len = c1.outbound_change.len;
            bad_slices[1].ptr = NULL;
            bad_slices[1].len = 4u;
            CHECK(
                arca_runtime_apply_changes(v11_b, bad_slices, 2u, &app) == ARCA_STATUS_NULL_POINTER,
                "null slice ptr with len > 0 rejected before mutation"
            );
        }
        {
            ArcaByteSlice batch_slices[2];
            batch_slices[0].ptr = c2.outbound_change.ptr;
            batch_slices[0].len = c2.outbound_change.len;
            batch_slices[1].ptr = c1.outbound_change.ptr;
            batch_slices[1].len = c1.outbound_change.len;
            memset(&app, 0, sizeof(app));
            memset(&apply_batch, 0, sizeof(apply_batch));
            CHECK(
                arca_runtime_apply_changes_projected(
                    v11_b, batch_slices, 2u, &app, &apply_batch
                ) == ARCA_STATUS_OK &&
                app.accepted_changes == 2u && app.pending_changes == 0u &&
                memcmp(app.state_hash.bytes, c2.state_hash.bytes, 32u) == 0,
                "apply_changes_projected out-of-order batch"
            );
            CHECK(
                arca_validate_patch_batch(
                    cur_b, apply_batch.ptr, apply_batch.len, &next_cur, &disp
                ) == ARCA_STATUS_OK &&
                disp == ARCA_BATCH_DISPOSITION_APPLY && next_cur.revision == 1u,
                "apply_changes_projected advances cursor revision once"
            );
            arca_apply_result_free(&app);
            arca_buffer_free(&apply_batch);
        }

        arca_commit_result_free(&c1);
        arca_commit_result_free(&c2);
        arca_buffer_free(&b1);
        arca_buffer_free(&b2);
        CHECK(arca_runtime_destroy(&v11_b) == ARCA_STATUS_OK, "destroy v11_b");
        CHECK(arca_runtime_destroy(&v11_a) == ARCA_STATUS_OK, "destroy v11_a");
    }

    /* 15. Native C ABI v1.3 (ADR-0019 Amendment 1): all 21 additive symbols, 4 move-only structs,
     * subcodes (12, 3) & (12, 4), deferred-hash equivalence, >4,096-op chunked commits,
     * tombstone_subtree, budget_report, SuccessorIdMap seeding, structural privileges,
     * sanitized last_error_message, and ASan/UBSan leak-free destructors. */
    {
        ArcaId16 v13_doc = make_id(0x71u);
        ArcaId16 v13_scope = make_id(0x72u);
        ArcaId16 v13_actor_a = make_id(0x73u);
        ArcaId16 v13_actor_b = make_id(0x74u);
        ArcaRuntime *v13_a = NULL;
        ArcaRuntime *v13_b = NULL;
        ArcaByteBuffer keys;
        uint8_t quote_hash[32];
        uint8_t para_hash[32];
        uint8_t row_hash[32];
        CborBuf empty_map;
        CborBuf cmd;
        uint8_t structural_flag = 9u;
        ArcaByteBuffer err_msg;
        ArcaErrorDetail err;
        uint64_t tx_h = 0u;
        ArcaByteBuffer p_buf;
        ArcaByteBuffer c_buf;
        ArcaId16 quote_id;
        ArcaId16 para_id;
        ArcaId16 para_text_id;
        ArcaId16 comment_id;
        ArcaId16 row_id;
        ArcaDeferredCommitResult def_commit;
        ArcaDeferredApplyResult def_apply;
        ArcaHash32 h_a;
        ArcaHash32 h_b;
        uint64_t u_depth = 99u;
        uint64_t r_depth = 99u;
        uint64_t mark_id = 0u;
        uint8_t performed = 9u;

        /* Compile-time verification of v1.3 constants & struct sizes */
        CHECK(sizeof(ArcaDeferredCommitResult) == 112u, "sizeof(ArcaDeferredCommitResult) == 112");
        CHECK(sizeof(ArcaDeferredApplyResult) == 48u, "sizeof(ArcaDeferredApplyResult) == 48");
        CHECK(sizeof(ArcaChunkedCommitResult) == 152u, "sizeof(ArcaChunkedCommitResult) == 152");
        CHECK(sizeof(ArcaUndoToMarkResult) == 136u, "sizeof(ArcaUndoToMarkResult) == 136");
        CHECK(ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED == 3u, "subcode UndoMarkEvicted == 3");
        CHECK(ARCA_SUBCODE_STALE_UNDO_MARK_STALE == 4u, "subcode UndoMarkStale == 4");

        CHECK(arca_runtime_new(v13_doc, v13_scope, v13_actor_a, &v13_a) == ARCA_STATUS_OK, "v13_a new");
        CHECK(arca_runtime_new(v13_doc, v13_scope, v13_actor_b, &v13_b) == ARCA_STATUS_OK, "v13_b new");

        /* Authoring privileges */
        CHECK(
            arca_runtime_has_structural_privilege(v13_a, &structural_flag) == ARCA_STATUS_OK &&
                structural_flag == 0u,
            "v13 default structural privilege == 0"
        );
        CHECK(
            arca_runtime_set_authoring_privileges(v13_a, 2u) == ARCA_STATUS_INVALID_ARGUMENT,
            "v13 invalid boolean > 1 rejected"
        );
        CHECK(
            arca_runtime_set_authoring_privileges(v13_a, 1u) == ARCA_STATUS_OK,
            "v13 set structural privilege = 1"
        );
        CHECK(
            arca_runtime_has_structural_privilege(v13_a, &structural_flag) == ARCA_STATUS_OK &&
                structural_flag == 1u,
            "v13 structural privilege == 1"
        );
        CHECK(
            arca_runtime_set_authoring_privileges(v13_a, 0u) == ARCA_STATUS_OK,
            "v13 set structural privilege = 0"
        );

        /* Resolve official definitions */
        memset(&keys, 0, sizeof(keys));
        CHECK(arca_runtime_registry_keys(v13_a, &keys) == ARCA_STATUS_OK, "v13 registry_keys");
        CHECK(find_definition_hash(&keys, "core.blockquote", quote_hash), "v13 blockquote hash");
        CHECK(find_definition_hash(&keys, "core.paragraph", para_hash), "v13 paragraph hash");
        CHECK(find_definition_hash(&keys, "core.table-row", row_hash), "v13 table-row hash");
        arca_buffer_free(&keys);

        empty_map.len = 0u;
        cb_head(&empty_map, 5u, 0u);

        /* Placement refusal -> primary_value 1..=6 + sanitized last_error_message + clearing */
        CHECK(arca_runtime_begin_transaction(v13_a, 1u, &tx_h) == ARCA_STATUS_OK, "v13 bad tx begin");
        build_create_component(&cmd, "core.table-row", row_hash, &empty_map, &empty_map);
        memset(&p_buf, 0, sizeof(p_buf));
        memset(&c_buf, 0, sizeof(c_buf));
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK &&
                created_entry(&c_buf, 0u, 0u, &row_id),
            "v13 create table-row"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        build_attach_component(&cmd, &row_id, NULL, NULL);
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_INVALID_COMPONENT_PLACEMENT,
            "v13 attaching table-row at ScopeRoot fails InvalidPlacement"
        );
        memset(&err, 0, sizeof(err));
        CHECK(arca_runtime_last_error(v13_a, &err) == ARCA_STATUS_OK, "v13 last_error");
        CHECK(
            err.status == ARCA_STATUS_INVALID_COMPONENT_PLACEMENT &&
                err.subcode == ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT &&
                err.primary_value >= 1u && err.primary_value <= 6u,
            "v13 InvalidPlacement populates primary_value in 1..=6"
        );
        memset(&err_msg, 0, sizeof(err_msg));
        CHECK(
            arca_runtime_last_error_message(v13_a, &err_msg) == ARCA_STATUS_OK &&
                err_msg.len > 0u && err_msg.ptr != NULL,
            "v13 last_error_message returns non-empty sanitized detail"
        );
        CHECK(
            memcmp(err_msg.ptr, "reason=", 7u) == 0,
            "v13 last_error_message starts with reason="
        );
        arca_buffer_free(&err_msg);

        /* Malformed CBOR call must clear prior last_error_message */
        {
            static const uint8_t bad_cbor[] = {0xffu};
            CHECK(
                arca_runtime_execute_host_command(
                    v13_a, tx_h, bad_cbor, 1u, &p_buf, &c_buf
                ) == ARCA_STATUS_CODEC_ERROR,
                "v13 bad CBOR fails CodecError"
            );
            CHECK(
                arca_runtime_last_error_message(v13_a, &err_msg) == ARCA_STATUS_OK &&
                    err_msg.len == 0u && err_msg.owner == NULL,
                "v13 last_error_message cleared on subsequent fallible call"
            );
        }
        CHECK(arca_runtime_abort_transaction(v13_a, tx_h) == ARCA_STATUS_OK, "v13 abort bad tx");

        /* Build blockquote -> paragraph -> text("hello v1.3") -> comment via
         * arca_runtime_commit_transaction_deferred_hash. */
        CHECK(arca_runtime_begin_transaction(v13_a, 1u, &tx_h) == ARCA_STATUS_OK, "v13 tree tx begin");
        build_create_component(&cmd, "core.blockquote", quote_hash, &empty_map, &empty_map);
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK &&
                created_entry(&c_buf, 0u, 0u, &quote_id),
            "v13 create blockquote"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        build_attach_component(&cmd, &quote_id, NULL, NULL);
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK,
            "v13 attach blockquote at root"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        build_create_component(&cmd, "core.paragraph", para_hash, &empty_map, &empty_map);
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK &&
                created_entry(&c_buf, 0u, 0u, &para_id) &&
                created_entry(&c_buf, 1u, 1u, &para_text_id),
            "v13 create paragraph + owned text"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        build_attach_component(&cmd, &para_id, &quote_id, "content");
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK,
            "v13 attach paragraph into blockquote.content"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        /* InsertText (tag 1): [1, [text_id, 0, "hello v1.3"]] */
        cmd.len = 0u;
        cb_head(&cmd, 4u, 2u);
        cb_head(&cmd, 0u, 1u);
        cb_head(&cmd, 4u, 3u);
        cb_bytes(&cmd, para_text_id.bytes, 16u);
        cb_head(&cmd, 0u, 0u);
        cb_text(&cmd, "hello v1.3");
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK,
            "v13 insert text into paragraph"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        /* CreateComment (tag 5): [5, [text_id, 0, 5, "note", "user-1", "hello"]] */
        cmd.len = 0u;
        cb_head(&cmd, 4u, 2u);
        cb_head(&cmd, 0u, 5u);
        cb_head(&cmd, 4u, 6u);
        cb_bytes(&cmd, para_text_id.bytes, 16u);
        cb_head(&cmd, 0u, 0u);
        cb_head(&cmd, 0u, 5u);
        cb_text(&cmd, "note");
        cb_text(&cmd, "user-1");
        cb_text(&cmd, "hello");
        CHECK(
            arca_runtime_execute_host_command(
                v13_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
            ) == ARCA_STATUS_OK &&
                created_entry(&c_buf, 0u, 2u, &comment_id),
            "v13 create comment on paragraph text"
        );
        arca_buffer_free(&p_buf);
        arca_buffer_free(&c_buf);

        memset(&def_commit, 0, sizeof(def_commit));
        CHECK(
            arca_runtime_commit_transaction_deferred_hash(v13_a, tx_h, &def_commit) ==
                ARCA_STATUS_OK,
            "v13 commit_transaction_deferred_hash"
        );
        CHECK(
            def_commit.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1 &&
                def_commit.outbound_change.len > 0u,
            "v13 deferred commit populated"
        );

        /* Apply to v13_b via arca_runtime_apply_changes_deferred_hash */
        {
            ArcaByteSlice s;
            s.ptr = def_commit.outbound_change.ptr;
            s.len = def_commit.outbound_change.len;
            memset(&def_apply, 0, sizeof(def_apply));
            CHECK(
                arca_runtime_apply_changes_deferred_hash(v13_b, &s, 1u, &def_apply) ==
                    ARCA_STATUS_OK &&
                    def_apply.accepted_changes == 1u && def_apply.pending_changes == 0u &&
                    def_apply.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1,
                "v13 apply_changes_deferred_hash"
            );
            arca_deferred_apply_result_free(&def_apply);
            arca_deferred_apply_result_free(&def_apply);
            arca_deferred_apply_result_free(NULL);
        }
        arca_deferred_commit_result_free(&def_commit);
        arca_deferred_commit_result_free(&def_commit);
        arca_deferred_commit_result_free(NULL);

        memset(&h_a, 0, sizeof(h_a));
        memset(&h_b, 0, sizeof(h_b));
        CHECK(arca_runtime_state_hash(v13_a, &h_a) == ARCA_STATUS_OK, "v13_a state_hash");
        CHECK(arca_runtime_state_hash(v13_b, &h_b) == ARCA_STATUS_OK, "v13_b state_hash");
        CHECK(memcmp(h_a.bytes, h_b.bytes, 32u) == 0, "v13 deferred commit+apply state_hash converges");

        /* Budget report CBOR: [1, highest-tier, dimensions] */
        {
            ArcaByteBuffer rep;
            size_t pos = 0u;
            uint8_t major = 0u;
            uint64_t arr_len = 0u;
            uint64_t ver_num = 0u;
            memset(&rep, 0, sizeof(rep));
            CHECK(arca_runtime_budget_report(v13_a, &rep) == ARCA_STATUS_OK, "v13 budget_report");
            CHECK(
                cbor_read_head(rep.ptr, (size_t)rep.len, &pos, &major, &arr_len) &&
                    major == 4u && arr_len == 3u &&
                    cbor_read_head(rep.ptr, (size_t)rep.len, &pos, &major, &ver_num) &&
                    major == 0u && ver_num == 1u,
                "v13 budget_report decodes canonical budget-report-view v1"
            );
            arca_buffer_free(&rep);
        }

        /* Seed successor with SuccessorIdMap (Addition A): verify every component, text,
         * comment, and seed_text_run entry, then replay seed_changes on a fresh runtime! */
        {
            ArcaId16 s_doc = make_id(0x81u);
            ArcaId16 s_scope = make_id(0x82u);
            ArcaId16 s_actor = make_id(0x83u);
            ArcaByteBuffer seed_changes;
            ArcaByteBuffer id_map;
            ArcaByteSlice *seed_slices = NULL;
            uint64_t seed_count = 0u;
            size_t pos = 0u;
            uint8_t major = 0u;
            uint64_t top_len = 0u;
            uint64_t ver_num = 0u;
            ArcaId16 new_quote_id;
            ArcaId16 new_para_id;
            ArcaId16 new_text_id;
            ArcaId16 new_comment_id;
            int found_quote = 0;
            int found_para = 0;
            int found_text = 0;
            int found_comment = 0;
            uint64_t comp_cnt = 0u;
            uint64_t text_cnt = 0u;
            uint64_t cmt_cnt = 0u;
            uint64_t runs_cnt = 0u;
            ArcaRuntime *succ_rt = NULL;

            memset(&seed_changes, 0, sizeof(seed_changes));
            memset(&id_map, 0, sizeof(id_map));
            CHECK(
                arca_runtime_seed_successor_with_id_map(
                    v13_a, s_doc, s_scope, s_actor, &seed_changes, &id_map
                ) == ARCA_STATUS_OK,
                "v13 seed_successor_with_id_map"
            );
            CHECK(
                cbor_parse_bstr_array(&seed_changes, &seed_slices, &seed_count) && seed_count >= 1u,
                "v13 seed_changes_cbor is non-empty [* bstr]"
            );
            CHECK(
                cbor_read_head(id_map.ptr, (size_t)id_map.len, &pos, &major, &top_len) &&
                    major == 4u && top_len == 5u &&
                    cbor_read_head(id_map.ptr, (size_t)id_map.len, &pos, &major, &ver_num) &&
                    major == 0u && ver_num == 1u,
                "v13 successor-id-map header [1, ...]"
            );
            {
                size_t comp_pos = pos;
                CHECK(
                    cbor_scan_id_pairs(
                        id_map.ptr, (size_t)id_map.len, &comp_pos, &quote_id, &new_quote_id,
                        &found_quote, &comp_cnt
                    ) && found_quote && comp_cnt == 2u,
                    "v13 id_map maps blockquote component"
                );
                CHECK(
                    cbor_scan_id_pairs(
                        id_map.ptr, (size_t)id_map.len, &pos, &para_id, &new_para_id,
                        &found_para, &comp_cnt
                    ) && found_para,
                    "v13 id_map maps paragraph component"
                );
            }
            CHECK(
                cbor_scan_id_pairs(
                    id_map.ptr, (size_t)id_map.len, &pos, &para_text_id, &new_text_id,
                    &found_text, &text_cnt
                ) && found_text && text_cnt == 1u,
                "v13 id_map maps owned text"
            );
            CHECK(
                cbor_scan_id_pairs(
                    id_map.ptr, (size_t)id_map.len, &pos, &comment_id, &new_comment_id,
                    &found_comment, &cmt_cnt
                ) && found_comment && cmt_cnt == 1u,
                "v13 id_map maps comment"
            );
            /* Verify seed_text_runs array has 1 entry keyed by new_text_id */
            CHECK(
                cbor_read_head(id_map.ptr, (size_t)id_map.len, &pos, &major, &runs_cnt) &&
                    major == 4u && runs_cnt == 1u,
                "v13 id_map has 1 seed_text_runs entry"
            );
            {
                uint64_t entry_len = 0u;
                const uint8_t *run_tid = NULL;
                size_t run_tid_len = 0u;
                uint64_t spans_len = 0u;
                CHECK(
                    cbor_read_head(id_map.ptr, (size_t)id_map.len, &pos, &major, &entry_len) &&
                        major == 4u && entry_len == 2u &&
                        cbor_read_bstr(id_map.ptr, (size_t)id_map.len, &pos, &run_tid, &run_tid_len) &&
                        run_tid_len == 16u && memcmp(run_tid, new_text_id.bytes, 16u) == 0 &&
                        cbor_read_head(id_map.ptr, (size_t)id_map.len, &pos, &major, &spans_len) &&
                        major == 4u && spans_len >= 1u,
                    "v13 id_map seed_text_runs maps new_text_id with >=1 span"
                );
            }

            CHECK(arca_runtime_new(s_doc, s_scope, s_actor, &succ_rt) == ARCA_STATUS_OK, "v13 succ_rt new");
            memset(&def_apply, 0, sizeof(def_apply));
            CHECK(
                arca_runtime_apply_changes_deferred_hash(
                    succ_rt, seed_slices, seed_count, &def_apply
                ) == ARCA_STATUS_OK && def_apply.accepted_changes == seed_count,
                "v13 replay seed_changes on successor"
            );
            arca_deferred_apply_result_free(&def_apply);
            CHECK(visible_equals(succ_rt, new_text_id, "hello v1.3"), "v13 successor text preserved");
            CHECK(arca_runtime_destroy(&succ_rt) == ARCA_STATUS_OK, "v13 destroy succ_rt");
            free(seed_slices);
            arca_buffer_free(&seed_changes);
            arca_buffer_free(&id_map);
        }

        /* undo_mark + tombstone_subtree_deferred_hash + undo/redo_depth + undo/redo_deferred_hash
         * + undo_to_mark_deferred_hash + UndoMarkStale (12, 4). */
        CHECK(arca_runtime_close_undo_group(v13_a) == ARCA_STATUS_OK, "v13 close_undo_group before mark");
        CHECK(arca_runtime_undo_mark(v13_a, &mark_id) == ARCA_STATUS_OK && mark_id >= 1u, "v13 undo_mark");
        memset(&def_commit, 0, sizeof(def_commit));
        CHECK(
            arca_runtime_tombstone_subtree_deferred_hash(v13_a, quote_id, 1u, &def_commit) ==
                ARCA_STATUS_OK && def_commit.outbound_change.len > 0u,
            "v13 tombstone_subtree_deferred_hash"
        );
        arca_deferred_commit_result_free(&def_commit);

        CHECK(arca_runtime_undo_depth(v13_a, &u_depth) == ARCA_STATUS_OK && u_depth == 2u, "v13 undo_depth == 2");
        CHECK(arca_runtime_redo_depth(v13_a, &r_depth) == ARCA_STATUS_OK && r_depth == 0u, "v13 redo_depth == 0");

        memset(&def_commit, 0, sizeof(def_commit));
        CHECK(
            arca_runtime_undo_deferred_hash(v13_a, &performed, &def_commit) == ARCA_STATUS_OK &&
                performed == 1u && def_commit.outbound_change.len > 0u,
            "v13 undo_deferred_hash performed == 1"
        );
        arca_deferred_commit_result_free(&def_commit);
        CHECK(arca_runtime_undo_depth(v13_a, &u_depth) == ARCA_STATUS_OK && u_depth == 1u, "v13 undo_depth == 1");
        CHECK(arca_runtime_redo_depth(v13_a, &r_depth) == ARCA_STATUS_OK && r_depth == 1u, "v13 redo_depth == 1");

        memset(&def_commit, 0, sizeof(def_commit));
        CHECK(
            arca_runtime_redo_deferred_hash(v13_a, &performed, &def_commit) == ARCA_STATUS_OK &&
                performed == 1u && def_commit.outbound_change.len > 0u,
            "v13 redo_deferred_hash performed == 1"
        );
        arca_deferred_commit_result_free(&def_commit);

        /* Empty redo stack -> performed == 0 and zeroed struct */
        CHECK(
            arca_runtime_redo_deferred_hash(v13_a, &performed, &def_commit) == ARCA_STATUS_OK &&
                performed == 0u && def_commit.outbound_change.owner == NULL &&
                def_commit.patch_format_version == 0u,
            "v13 redo_deferred_hash empty stack performed == 0"
        );

        {
            ArcaUndoToMarkResult um_res;
            ArcaByteSlice *um_ids = NULL;
            uint64_t um_id_cnt = 0u;
            memset(&um_res, 0, sizeof(um_res));
            CHECK(
                arca_runtime_undo_to_mark_deferred_hash(v13_a, mark_id, &um_res) == ARCA_STATUS_OK &&
                    um_res.mark_id == mark_id && um_res.undo_depth == 1u &&
                    um_res.redo_depth == 1u && um_res.can_undo == 1u && um_res.can_redo == 1u &&
                    um_res.has_state_hash == 0u &&
                    um_res.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1,
                "v13 undo_to_mark_deferred_hash"
            );
            CHECK(
                cbor_parse_bstr_array(&um_res.change_ids_cbor, &um_ids, &um_id_cnt) &&
                    um_id_cnt == 1u && um_ids[0].len == 32u,
                "v13 undo_to_mark_deferred_hash produced 1 change_id"
            );
            free(um_ids);
            arca_undo_to_mark_result_free(&um_res);
            arca_undo_to_mark_result_free(&um_res);
            arca_undo_to_mark_result_free(NULL);

            /* Non-existent mark -> ARCA_STATUS_STALE_TRANSACTION + ARCA_SUBCODE_STALE_UNDO_MARK_STALE */
            CHECK(
                arca_runtime_undo_to_mark_deferred_hash(v13_a, 999999ull, &um_res) ==
                    ARCA_STATUS_STALE_TRANSACTION,
                "v13 stale mark rejected"
            );
            CHECK(
                arca_runtime_last_error(v13_a, &err) == ARCA_STATUS_OK &&
                    err.status == ARCA_STATUS_STALE_TRANSACTION &&
                    err.subcode == ARCA_SUBCODE_STALE_UNDO_MARK_STALE,
                "v13 stale mark subcode == 4"
            );
        }

        /* UndoMarkEvicted (12, 3) after >1,000 undo groups via transact_host_command_deferred_hash */
        {
            ArcaRuntime *ev_rt = NULL;
            ArcaId16 ev_text;
            uint64_t ev_mark = 0u;
            ArcaUndoToMarkResult ev_res;
            uint32_t step_i;
            CHECK(
                arca_runtime_new(make_id(0x88u), make_id(0x89u), make_id(0x8au), &ev_rt) ==
                    ARCA_STATUS_OK,
                "v13 ev_rt new"
            );
            CHECK(create_root_text(ev_rt, &ev_text, NULL), "v13 ev_rt root text");
            CHECK(arca_runtime_undo_mark(ev_rt, &ev_mark) == ARCA_STATUS_OK, "v13 ev_rt undo_mark");
            cmd.len = 0u;
            cb_head(&cmd, 4u, 2u);
            cb_head(&cmd, 0u, 1u);
            cb_head(&cmd, 4u, 3u);
            cb_bytes(&cmd, ev_text.bytes, 16u);
            cb_head(&cmd, 0u, 0u);
            cb_text(&cmd, "z");
            for (step_i = 0u; step_i < 1005u; ++step_i) {
                CHECK(arca_runtime_close_undo_group(ev_rt) == ARCA_STATUS_OK, "v13 ev close group");
                memset(&def_commit, 0, sizeof(def_commit));
                CHECK(
                    arca_runtime_transact_host_command_deferred_hash(
                        ev_rt, 1u, cmd.bytes, (uint64_t)cmd.len, &def_commit
                    ) == ARCA_STATUS_OK,
                    "v13 transact_host_command_deferred_hash"
                );
                arca_deferred_commit_result_free(&def_commit);
            }
            memset(&ev_res, 0, sizeof(ev_res));
            CHECK(
                arca_runtime_undo_to_mark_deferred_hash(ev_rt, ev_mark, &ev_res) ==
                    ARCA_STATUS_STALE_TRANSACTION,
                "v13 evicted mark rejected"
            );
            CHECK(
                arca_runtime_last_error(ev_rt, &err) == ARCA_STATUS_OK &&
                    err.status == ARCA_STATUS_STALE_TRANSACTION &&
                    err.subcode == ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED,
                "v13 evicted mark subcode == 3"
            );
            CHECK(arca_runtime_destroy(&ev_rt) == ARCA_STATUS_OK, "v13 destroy ev_rt");
        }

        /* Chunked commits (>4,096 ops) via BOTH:
         * 1. arca_runtime_commit_transaction_chunked_deferred_hash
         * 2. arca_runtime_transact_host_command_chunked_deferred_hash */
        {
            ArcaId16 ch_doc = make_id(0x91u);
            ArcaId16 ch_scope = make_id(0x92u);
            ArcaRuntime *ch_a = NULL;
            ArcaRuntime *ch_b = NULL;
            ArcaId16 ch_text;
            ArcaCommitResult root_c;
            ArcaByteSlice root_s;
            ArcaChunkedCommitResult ch_res;
            ArcaByteSlice *ch_slices = NULL;
            uint64_t ch_count = 0u;
            uint32_t op_i;

            CHECK(arca_runtime_new(ch_doc, ch_scope, make_id(0x93u), &ch_a) == ARCA_STATUS_OK, "ch_a");
            CHECK(arca_runtime_new(ch_doc, ch_scope, make_id(0x94u), &ch_b) == ARCA_STATUS_OK, "ch_b");
            memset(&root_c, 0, sizeof(root_c));
            CHECK(create_root_text(ch_a, &ch_text, &root_c), "ch_a create root text");
            root_s.ptr = root_c.outbound_change.ptr;
            root_s.len = root_c.outbound_change.len;
            memset(&def_apply, 0, sizeof(def_apply));
            CHECK(
                arca_runtime_apply_changes_deferred_hash(ch_b, &root_s, 1u, &def_apply) ==
                    ARCA_STATUS_OK,
                "ch_b apply root text"
            );
            arca_deferred_apply_result_free(&def_apply);
            arca_commit_result_free(&root_c);

            /* (a) 4,200 staged steps committed via arca_runtime_commit_transaction_chunked_deferred_hash */
            cmd.len = 0u;
            cb_head(&cmd, 4u, 2u);
            cb_head(&cmd, 0u, 1u);
            cb_head(&cmd, 4u, 3u);
            cb_bytes(&cmd, ch_text.bytes, 16u);
            cb_head(&cmd, 0u, 0u);
            cb_text(&cmd, "a");
            CHECK(arca_runtime_begin_transaction(ch_a, 1u, &tx_h) == ARCA_STATUS_OK, "ch_a begin tx");
            for (op_i = 0u; op_i < 4200u; ++op_i) {
                CHECK(
                    arca_runtime_execute_host_command(
                        ch_a, tx_h, cmd.bytes, (uint64_t)cmd.len, &p_buf, &c_buf
                    ) == ARCA_STATUS_OK,
                    "ch_a execute step"
                );
                arca_buffer_free(&p_buf);
                arca_buffer_free(&c_buf);
            }
            memset(&ch_res, 0, sizeof(ch_res));
            CHECK(
                arca_runtime_commit_transaction_chunked_deferred_hash(ch_a, tx_h, &ch_res) ==
                    ARCA_STATUS_OK &&
                    ch_res.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1 &&
                    ch_res.has_state_hash == 0u,
                "v13 commit_transaction_chunked_deferred_hash >4,096 ops"
            );
            CHECK(
                cbor_parse_bstr_array(&ch_res.changes_cbor, &ch_slices, &ch_count) &&
                    ch_count >= 3u,
                "v13 chunked commit split into >=3 chunks"
            );
            memset(&def_apply, 0, sizeof(def_apply));
            CHECK(
                arca_runtime_apply_changes_deferred_hash(ch_b, ch_slices, ch_count, &def_apply) ==
                    ARCA_STATUS_OK && def_apply.accepted_changes == ch_count,
                "ch_b apply chunked commit"
            );
            arca_deferred_apply_result_free(&def_apply);
            free(ch_slices);
            arca_chunked_commit_result_free(&ch_res);
            arca_chunked_commit_result_free(&ch_res);
            arca_chunked_commit_result_free(NULL);

            /* (b) 4,200 steps encoded as one bulk host-transaction (tag 14: [14, [step * 4200]])
             * committed via arca_runtime_transact_host_command_chunked_deferred_hash */
            {
                const uint32_t bulk_n = 4200u;
                size_t bulk_cap = 16u + (size_t)bulk_n * cmd.len;
                uint8_t *bulk_buf = (uint8_t *)malloc(bulk_cap);
                size_t bulk_pos = 0u;
                CHECK(bulk_buf != NULL, "alloc bulk_buf");
                /* [14, array(4200)] -> 0x82 0x0e 0x99 0x10 0x68 */
                bulk_buf[bulk_pos++] = 0x82u;
                bulk_buf[bulk_pos++] = 0x0eu;
                bulk_buf[bulk_pos++] = 0x99u;
                bulk_buf[bulk_pos++] = (uint8_t)((bulk_n >> 8) & 0xffu);
                bulk_buf[bulk_pos++] = (uint8_t)(bulk_n & 0xffu);
                for (op_i = 0u; op_i < bulk_n; ++op_i) {
                    memcpy(bulk_buf + bulk_pos, cmd.bytes, cmd.len);
                    bulk_pos += cmd.len;
                }
                memset(&ch_res, 0, sizeof(ch_res));
                CHECK(
                    arca_runtime_transact_host_command_chunked_deferred_hash(
                        ch_a, 1u, bulk_buf, (uint64_t)bulk_pos, &ch_res
                    ) == ARCA_STATUS_OK &&
                        ch_res.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1 &&
                        ch_res.has_state_hash == 0u,
                    "v13 transact_host_command_chunked_deferred_hash >4,096 ops"
                );
                free(bulk_buf);
                CHECK(
                    cbor_parse_bstr_array(&ch_res.changes_cbor, &ch_slices, &ch_count) &&
                        ch_count >= 3u,
                    "v13 bulk host command split into >=3 chunks"
                );
                memset(&def_apply, 0, sizeof(def_apply));
                CHECK(
                    arca_runtime_apply_changes_deferred_hash(
                        ch_b, ch_slices, ch_count, &def_apply
                    ) == ARCA_STATUS_OK && def_apply.accepted_changes == ch_count,
                    "ch_b apply bulk chunked commit"
                );
                arca_deferred_apply_result_free(&def_apply);
                free(ch_slices);
                arca_chunked_commit_result_free(&ch_res);
            }

            CHECK(arca_runtime_state_hash(ch_a, &h_a) == ARCA_STATUS_OK, "ch_a state_hash");
            CHECK(arca_runtime_state_hash(ch_b, &h_b) == ARCA_STATUS_OK, "ch_b state_hash");
            CHECK(memcmp(h_a.bytes, h_b.bytes, 32u) == 0, "chunked peers converge bit-for-bit");
            CHECK(arca_runtime_destroy(&ch_b) == ARCA_STATUS_OK, "destroy ch_b");
            CHECK(arca_runtime_destroy(&ch_a) == ARCA_STATUS_OK, "destroy ch_a");
        }

        /* Wave D additive v1.3 entry points:
         * arca_runtime_set_principal_id, arca_runtime_principal_id,
         * arca_runtime_exact_budget_report, and
         * arca_runtime_tombstone_subtree_chunked_deferred_hash. */
        {
            const char *principal_str = "user:c-abi-wave-d";
            ArcaByteBuffer principal_buf;
            ArcaByteBuffer exact_rep;
            ArcaChunkedCommitResult tomb_chunked;
            ArcaByteSlice *tomb_slices = NULL;
            uint64_t tomb_count = 0u;
            uint8_t bad_utf8[2] = {0xffu, 0xfeu};

            memset(&principal_buf, 0, sizeof(principal_buf));
            CHECK(
                arca_runtime_principal_id(v13_a, &principal_buf) == ARCA_STATUS_OK &&
                    principal_buf.ptr == NULL && principal_buf.len == 0u &&
                    principal_buf.owner == NULL,
                "v13 principal_id initially empty"
            );
            CHECK(
                arca_runtime_set_principal_id(v13_a, NULL, 4u) == ARCA_STATUS_NULL_POINTER,
                "v13 set_principal_id rejects (NULL, >0)"
            );
            CHECK(
                arca_runtime_set_principal_id(v13_a, bad_utf8, 2u) == ARCA_STATUS_INVALID_UTF8,
                "v13 set_principal_id rejects invalid UTF-8"
            );
            CHECK(
                arca_runtime_set_principal_id(
                    v13_a, (const uint8_t *)principal_str, (uint64_t)strlen(principal_str)
                ) == ARCA_STATUS_OK,
                "v13 set_principal_id valid UTF-8"
            );
            CHECK(
                arca_runtime_principal_id(v13_a, &principal_buf) == ARCA_STATUS_OK &&
                    principal_buf.len == (uint64_t)strlen(principal_str) &&
                    memcmp(principal_buf.ptr, principal_str, (size_t)principal_buf.len) == 0,
                "v13 principal_id round-trips UTF-8"
            );
            arca_buffer_free(&principal_buf);
            CHECK(
                arca_runtime_set_principal_id(v13_a, NULL, 0u) == ARCA_STATUS_OK,
                "v13 set_principal_id clears with (NULL, 0)"
            );
            CHECK(
                arca_runtime_principal_id(v13_a, &principal_buf) == ARCA_STATUS_OK &&
                    principal_buf.len == 0u && principal_buf.ptr == NULL,
                "v13 principal_id cleared to empty"
            );

            memset(&exact_rep, 0, sizeof(exact_rep));
            CHECK(
                arca_runtime_exact_budget_report(v13_a, &exact_rep) == ARCA_STATUS_OK &&
                    exact_rep.len > 0u,
                "v13 exact_budget_report returns canonical CBOR"
            );
            arca_buffer_free(&exact_rep);

            memset(&tomb_chunked, 0, sizeof(tomb_chunked));
            CHECK(
                arca_runtime_tombstone_subtree_chunked_deferred_hash(
                    v13_a, quote_id, 1u, &tomb_chunked
                ) == ARCA_STATUS_OK &&
                    tomb_chunked.has_state_hash == 0u &&
                    tomb_chunked.patch_format_version == ARCA_PATCH_FORMAT_VERSION_V1,
                "v13 tombstone_subtree_chunked_deferred_hash"
            );
            CHECK(
                cbor_parse_bstr_array(&tomb_chunked.changes_cbor, &tomb_slices, &tomb_count) &&
                    tomb_count >= 1u,
                "v13 tombstone_subtree_chunked_deferred_hash emitted >=1 change"
            );
            free(tomb_slices);
            arca_chunked_commit_result_free(&tomb_chunked);
            arca_chunked_commit_result_free(&tomb_chunked);
            arca_chunked_commit_result_free(NULL);
        }

        CHECK(arca_runtime_destroy(&v13_b) == ARCA_STATUS_OK, "destroy v13_b");
        CHECK(arca_runtime_destroy(&v13_a) == ARCA_STATUS_OK, "destroy v13_a");
    }

    return 0;
}
