// Taba's narrow ABI adapter. The SDK interfaces are from the unmodified 26.06 source.
#include "Common/MyWindows.h"
#include "Common/MyInitGuid.h"
#include "7zip/Archive/IArchive.h"
#include "7zip/IPassword.h"
#include <atomic>
#include <algorithm>
#include <vector>
#include <cstdint>
#include <new>
#include <limits>
#include <cstring>

namespace {
using U = UInt64;
using D = UInt32;
using W = const wchar_t *;

struct Row {
    W path, method;
    U size, packed, mtime, ctime, atime;
    D index, crc, attributes, flags, path_len;
};
struct FileSpec {
    W disk;
    U size, mtime, file_index;
    D volume;
};
struct Item {
    FileSpec file;
    W path;
    D index, dir;
};
struct Request {
    W dll, password, target;
    const FileSpec *parts;
    const Item *items;
    void *user;
    int (*notify)(void *, D, D, U);
    int (*row)(void *, const Row *);
    int (*created)(void *, D, D, U);
    D mode, format, part_count, count, level, dict, headers;
};
struct Job {
    const Request &r;
    std::atomic<int> error{0};
    std::atomic<bool> asked{false};
    D bad = 0xffffffff;
    HRESULT fail(int code) {
        int ok = 0;
        error.compare_exchange_strong(ok, code);
        return E_ABORT;
    }
    HRESULT io() {
        auto c = GetLastError();
        return fail(c == ERROR_DISK_FULL                                         ? 15
                    : (c == ERROR_ACCESS_DENIED || c == ERROR_SHARING_VIOLATION) ? 14
                                                                                 : 10);
    }
    HRESULT check(D kind = 0, D i = 0, U bytes = 0) {
        if (error.load() != 0)
            return E_ABORT;
        if (r.notify(r.user, kind, i, bytes))
            return fail(1);
        return S_OK;
    }
    HRESULT password(BSTR *out) {
        asked = true;
        if (!r.password)
            return fail(2);
        *out = SysAllocString(r.password);
        return *out ? S_OK : E_OUTOFMEMORY;
    }
    int result(HRESULT hr) {
        if (error)
            return error;
        if (hr == S_OK)
            return 0;
        if (hr == E_NOTIMPL)
            return 5;
        if (hr == E_INVALIDARG)
            return 7;
        if (hr == E_OUTOFMEMORY)
            return 8;
        if (asked && r.mode != 3)
            return 3;
        return 4;
    }
};
#define REFCOUNT                                                                                       \
    std::atomic<ULONG> refs{1};                                                                        \
    ULONG STDMETHODCALLTYPE AddRef() noexcept override {                                               \
        return ++refs;                                                                                 \
    }                                                                                                  \
    ULONG STDMETHODCALLTYPE Release() noexcept override {                                              \
        auto n = --refs;                                                                               \
        if (n == 0)                                                                                    \
            delete this;                                                                               \
        return n;                                                                                      \
    }
#define QUERY(base)                                                                                    \
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void **out) noexcept override {                \
        if (id == IID_IUnknown || id == IID_##base)                                                    \
            *out = static_cast<base *>(this);
#define MORE(base) else if (id == IID_##base) *out = static_cast<base *>(this);
#define END_QUERY                                                                                      \
    else {                                                                                             \
        *out = nullptr;                                                                                \
        return E_NOINTERFACE;                                                                          \
    }                                                                                                  \
    AddRef();                                                                                          \
    return S_OK;                                                                                       \
    }
#define HR HRESULT STDMETHODCALLTYPE
#define CHECK(x)                                                                                       \
    do {                                                                                               \
        HRESULT hr_ = (x);                                                                             \
        if (hr_ != S_OK)                                                                               \
            return hr_;                                                                                \
    } while (0)
template <class I> struct Owned {
    I *p;
    explicit Owned(I *v = nullptr) : p(v) {}
    Owned(const Owned &) = delete;
    ~Owned() {
        if (p)
            p->Release();
    }
    I *operator->() const { return p; }
    void **put() { return reinterpret_cast<void **>(&p); }
};
struct Handle {
    HANDLE h;
    Handle(W path, bool output)
        : h(CreateFileW(path, output ? GENERIC_WRITE : GENERIC_READ, output ? 0 : FILE_SHARE_READ,
                        nullptr, output ? CREATE_NEW : OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, nullptr)) {}
    Handle(Handle &&other) noexcept : h(other.h) { other.h = INVALID_HANDLE_VALUE; }
    Handle(const Handle &) = delete;
    ~Handle() {
        if (valid())
            CloseHandle(h);
    }
    bool valid() const { return h != INVALID_HANDLE_VALUE; }
};
struct Input final : IInStream {
    REFCOUNT
    QUERY(IInStream) MORE(ISequentialInStream) END_QUERY
    Job &job;
    std::vector<Handle> files;
    std::vector<U> offsets{0};
    U pos = 0;
    bool source;
    Input(Job &j, bool s) : job(j), source(s) {}
    HRESULT add(const FileSpec &expected) {
        auto &file = files.emplace_back(expected.disk, false);
        if (!file.valid())
            return job.io();
        BY_HANDLE_FILE_INFORMATION info{};
        if (!GetFileInformationByHandle(file.h, &info))
            return job.io();
        if (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT))
            return job.fail(11);
        U n = (U(info.nFileSizeHigh) << 32) | info.nFileSizeLow;
        // A matching path, length and timestamp alone cannot identify a
        // replaced source. Compare the actual non-share-delete input handle.
        U file_index = (U(info.nFileIndexHigh) << 32) | info.nFileIndexLow;
        U mtime = (U(info.ftLastWriteTime.dwHighDateTime) << 32) | info.ftLastWriteTime.dwLowDateTime;
        if (n != expected.size || file_index != expected.file_index ||
            info.dwVolumeSerialNumber != expected.volume || (expected.mtime && mtime != expected.mtime))
            return job.fail(12);
        if (n > INT64_MAX - offsets.back())
            return job.fail(8);
        offsets.push_back(offsets.back() + n);
        return S_OK;
    }
    HR Read(void *data, D size, D *done) noexcept override {
        if (done)
            *done = 0;
        CHECK(job.check());
        if (pos >= offsets.back() || !size)
            return S_OK;
        auto index = std::upper_bound(offsets.begin(), offsets.end(), pos) - offsets.begin() - 1;
        HANDLE h = files[index].h;
        LARGE_INTEGER to{};
        to.QuadPart = pos - offsets[index];
        if (!SetFilePointerEx(h, to, nullptr, FILE_BEGIN))
            return job.io();
        DWORD read = 0;
        if (!ReadFile(h, data, (DWORD)std::min<U>({size, offsets[index + 1] - pos, 262144}), &read,
                      nullptr))
            return job.io();
        if (!read)
            return job.fail(10);
        pos += read;
        if (done)
            *done = read;
        return job.check(source ? 4 : 5, 0, read);
    }
    HR Seek(Int64 by, D origin, U *newpos) noexcept override {
        if (origin > 2)
            return STG_E_INVALIDFUNCTION;
        U base = origin == 0 ? 0 : (origin == 1 ? pos : offsets.back());
        if (by < 0 && base < 0 - U(by))
            return STG_E_SEEKERROR;
        if (by > 0 && base > INT64_MAX - U(by))
            return STG_E_SEEKERROR;
        pos = base + by;
        if (newpos)
            *newpos = pos;
        return S_OK;
    }
};
struct Output final : IOutStream {
    REFCOUNT
    QUERY(IOutStream) MORE(ISequentialOutStream) END_QUERY
    Job &job;
    Handle file;
    U pos = 0, limit;
    Output(Job &j, W path, U max) : job(j), file(path, true), limit(max) {}
    HRESULT register_file(D slot) {
        BY_HANDLE_FILE_INFORMATION info{};
        if (!GetFileInformationByHandle(file.h, &info))
            return job.io();
        U index = (U(info.nFileIndexHigh) << 32) | info.nFileIndexLow;
        if (job.r.created(job.r.user, slot, info.dwVolumeSerialNumber, index))
            return job.fail(12);
        return S_OK;
    }
    HR Write(const void *data, D size, D *done) noexcept override {
        if (done)
            *done = 0;
        CHECK(job.check());
        if (pos > limit || limit - pos < size)
            return job.fail(8);
        DWORD n = 0;
        if (!WriteFile(file.h, data, size, &n, nullptr))
            return job.io();
        pos += n;
        if (done)
            *done = n;
        return job.check(6, 0, n);
    }
    HR Seek(Int64 by, D origin, U *newpos) noexcept override {
        if (origin > 2)
            return STG_E_INVALIDFUNCTION;
        LARGE_INTEGER to{}, at{};
        to.QuadPart = by;
        if (!SetFilePointerEx(file.h, to, &at, origin))
            return job.io();
        pos = at.QuadPart;
        if (newpos)
            *newpos = pos;
        return S_OK;
    }
    HR SetSize(U n) noexcept override {
        if (n > limit)
            return job.fail(8);
        auto old = pos;
        CHECK(Seek(n, 0, nullptr));
        if (!SetEndOfFile(file.h))
            return job.io();
        return Seek(old, 0, nullptr);
    }
};
struct Open final : IArchiveOpenCallback, ICryptoGetTextPassword {
    Job &job;
    explicit Open(Job &j) : job(j) {}
    REFCOUNT
    QUERY(IArchiveOpenCallback)
    MORE(ICryptoGetTextPassword) END_QUERY
    HR SetTotal(const U *, const U *) noexcept override {
        return job.check();
    }
    HR SetCompleted(const U *, const U *) noexcept override { return job.check(); }
    HR CryptoGetTextPassword(BSTR *pass) noexcept override { return job.password(pass); }
};
#define PROGRESS                                                                                       \
    HR SetTotal(U n) noexcept override {                                                               \
        return job.check(1, 0, n);                                                                     \
    }                                                                                                  \
    HR SetCompleted(const U *n) noexcept override {                                                    \
        return job.check(2, 0, n ? *n : 0);                                                            \
    }
struct Extract final : IArchiveExtractCallback, ICryptoGetTextPassword {
    Job &job;
    D index = 0;
    Int32 mode = 0;
    explicit Extract(Job &j) : job(j) {}
    REFCOUNT
    QUERY(IArchiveExtractCallback)
    MORE(IProgress) MORE(ICryptoGetTextPassword) END_QUERY
    PROGRESS
    HR CryptoGetTextPassword(BSTR *pass) noexcept override {
        return job.password(pass);
    }
    HR PrepareOperation(Int32 m) noexcept override {
        mode = m;
        return job.check();
    }
    HR GetStream(D i, ISequentialOutStream **out, Int32 m) noexcept override {
        *out = nullptr;
        index = i;
        CHECK(job.check(3, i));
        if (m != 0 || job.r.mode == 2)
            return S_OK;
        const auto &r = job.r;
        auto end = r.items + r.count;
        auto it = std::lower_bound(r.items, end, i, [](const Item &v, D id) { return v.index < id; });
        if (it == end || it->index != i || it->dir)
            return S_OK;
        auto *stream = new (std::nothrow) Output(job, it->file.disk, it->file.size);
        if (!stream)
            return E_OUTOFMEMORY;
        if (!stream->file.valid()) {
            auto hr = job.io();
            stream->Release();
            return hr;
        }
        const auto claimed = stream->register_file(static_cast<D>(it - r.items));
        if (claimed != S_OK) {
            stream->Release();
            return claimed;
        }
        *out = stream;
        return S_OK;
    }
    HR SetOperationResult(Int32 result) noexcept override {
        if (result) {
            job.bad = index;
            if (result == 1)
                return job.fail(5);
            if (result == 9 || (job.asked && (result == 2 || result == 3 || result == 8)))
                return job.fail(3);
            return job.fail(4);
        }
        return job.check(mode == 2 ? 0 : 7, index);
    }
};
struct Update final : IArchiveUpdateCallback, ICryptoGetTextPassword2, ICryptoGetTextPassword {
    Job &job;
    explicit Update(Job &j) : job(j) {}
    REFCOUNT
    QUERY(IArchiveUpdateCallback)
    MORE(IProgress) MORE(ICryptoGetTextPassword2) MORE(ICryptoGetTextPassword) END_QUERY
    PROGRESS
    HR CryptoGetTextPassword2(Int32 *defined, BSTR *pass) noexcept override {
        *defined = job.r.password ? 1 : 0;
        return *defined ? job.password(pass) : S_OK;
    }
    HR CryptoGetTextPassword(BSTR *pass) noexcept override { return job.password(pass); }
    HR GetUpdateItemInfo(D i, Int32 *data, Int32 *props, D *old) noexcept override {
        if (i >= job.r.count)
            return E_INVALIDARG;
        bool fresh = job.r.mode == 3;
        if (data)
            *data = fresh;
        if (props)
            *props = fresh;
        if (old)
            *old = fresh ? D(-1) : job.r.items[i].index;
        return job.check();
    }
    HR GetProperty(D i, PROPID id, PROPVARIANT *v) noexcept override {
        if (i >= job.r.count)
            return E_INVALIDARG;
        auto &it = job.r.items[i];
        PropVariantInit(v);
        switch (id) {
        case kpidPath:
            v->vt = VT_BSTR;
            v->bstrVal = SysAllocString(it.path);
            if (!v->bstrVal)
                return E_OUTOFMEMORY;
            break;
        case kpidIsDir:
        case kpidIsAnti:
            v->vt = VT_BOOL;
            v->boolVal = (id == kpidIsDir && it.dir) ? VARIANT_TRUE : VARIANT_FALSE;
            break;
        case kpidSize:
            v->vt = VT_UI8;
            v->uhVal.QuadPart = it.file.size;
            break;
        case kpidAttrib:
            v->vt = VT_UI4;
            v->ulVal = it.dir ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
            break;
        case kpidMTime:
            if (it.file.mtime) {
                v->vt = VT_FILETIME;
                std::memcpy(&v->filetime, &it.file.mtime, 8);
            }
            break;
        }
        return S_OK;
    }
    HR GetStream(D i, ISequentialInStream **out) noexcept override {
        *out = nullptr;
        if (i >= job.r.count)
            return E_INVALIDARG;
        CHECK(job.check(3, i));
        auto &it = job.r.items[i];
        if (it.dir || job.r.mode != 3)
            return S_OK;
        try {
            Owned<Input> file(new Input(job, true));
            const auto hr = file->add(it.file);
            if (hr != S_OK) {
                job.bad = i;
                return hr;
            }
            file->AddRef();
            *out = file.p;
            return S_OK;
        } catch (...) {
            return E_OUTOFMEMORY;
        }
    }
    HR SetOperationResult(Int32 result) noexcept override {
        return result ? job.fail(10) : job.check(7);
    }
};
struct Value : PROPVARIANT {
    Value() { PropVariantInit(this); }
    ~Value() { PropVariantClear(this); }
    U num(U other = 0) const {
        if (vt == VT_UI8)
            return uhVal.QuadPart;
        if (vt == VT_UI4)
            return ulVal;
        if (vt == VT_BOOL)
            return boolVal != 0;
        if (vt == VT_FILETIME) {
            U t;
            std::memcpy(&t, &filetime, 8);
            return t;
        }
        return other;
    }
    W str() const { return vt == VT_BSTR ? bstrVal : nullptr; }
    void text(W s) {
        vt = VT_BSTR;
        bstrVal = SysAllocString(s);
    }
    void u32(D v) {
        vt = VT_UI4;
        ulVal = v;
    }
    void boolean(bool b) {
        vt = VT_BOOL;
        boolVal = b ? VARIANT_TRUE : VARIANT_FALSE;
    }
};
HRESULT list(Job &job, IInArchive *arc, D count) {
    for (D i = 0; i < count; ++i) {
        if ((i % 128) == 0)
            CHECK(job.check(2, i, i));
        Row row{};
        row.index = i;
        Value path, method;
        CHECK(arc->GetProperty(i, kpidPath, &path));
        CHECK(arc->GetProperty(i, kpidMethod, &method));
        row.path = path.str();
        row.method = method.str();
        if (!row.path)
            return job.fail(11);
        row.path_len = SysStringLen(path.bstrVal);
        auto number = [&](PROPID id, U other = 0) -> U {
            Value v;
            if (arc->GetProperty(i, id, &v) != S_OK)
                return other;
            return v.num(other);
        };
        row.size = number(kpidSize, UINT64_MAX);
        row.packed = number(kpidPackSize, UINT64_MAX);
        row.mtime = number(kpidMTime);
        row.attributes = (D)number(kpidAttrib);
        row.ctime = number(kpidCTime);
        row.atime = number(kpidATime);
        Value comment;
        if (arc->GetProperty(i, kpidComment, &comment) == S_OK && comment.vt != VT_EMPTY)
            CHECK(job.check(10));
        if (number(kpidIsDir))
            row.flags |= 1;
        if (number(kpidEncrypted))
            row.flags |= 2;
        auto crc = number(kpidCRC, UINT64_MAX);
        if (crc != UINT64_MAX) {
            row.flags |= 4;
            row.crc = (D)crc;
        }
        auto posix = number(kpidPosixAttrib, row.attributes >> 16);
        if ((row.attributes & FILE_ATTRIBUTE_REPARSE_POINT) ||
            ((posix & 0170000) != 0 && (posix & 0170000) != 0100000 && (posix & 0170000) != 0040000) ||
            number(kpidIsAltStream) || number(kpidIsAnti))
            row.flags |= 8;
        for (auto id : {kpidSymLink, kpidHardLink, kpidNtReparse}) {
            Value v;
            if (arc->GetProperty(i, id, &v) == S_OK && v.vt != VT_EMPTY)
                row.flags |= 8;
        }
        const auto error=job.r.row(job.r.user, &row);
        if (error)
            return job.fail(error == 8 ? 8 : 11);
    }
    return S_OK;
}
HRESULT settings(Job &job, IOutArchive *arc) {
    Owned<ISetProperties> props;
    CHECK(arc->QueryInterface(IID_ISetProperties, props.put()));
    const auto &r = job.r;
    W keys[8];
    Value values[8];
    D n = 0;
    auto key = [&](W name) -> Value & {
        keys[n] = name;
        return values[n++];
    };
    key(L"x").u32(r.level);
    key(L"mt").u32(1);
    if (r.format == 7) {
        key(L"0").text(r.level ? L"LZMA2" : L"Copy");
        if (r.dict)
            key(L"0d").u32(r.dict);
        if (r.headers)
            key(L"he").boolean(true);
    } else {
        key(L"m").text(r.level ? L"Deflate" : L"Copy");
        if (r.password)
            key(L"em").text(L"AES256");
        key(L"cu").boolean(true);
    }
    return props->SetProperties(keys, values, n);
}
using Factory = HRESULT(WINAPI *)(const GUID *, const GUID *, void **);
HRESULT execute(Job &job, Factory create) {
    const auto &r = job.r;
    GUID handler = {0x23170F69, 0x40C1, 0x278A, {0x10, 0, 0, 1, 0x10, (BYTE)r.format, 0, 0}};
    Owned<IInArchive> arc;
    Owned<IOutArchive> writer;
    if (r.mode != 3) {
        CHECK(create(&handler, &IID_IInArchive, arc.put()));
        Owned<Input> source(new Input(job, false));
        for (D i = 0; i < r.part_count; i++)
            CHECK(source->add(r.parts[i]));
        Owned<Open> open(new Open(job));
        U start = 0;
        CHECK(arc->Open(source.p, &start, open.p));
        Value err;
        if (arc->GetArchiveProperty(kpidErrorFlags, &err) == S_OK && err.num())
            return job.fail(job.asked ? 3 : 4);
        Value warning;
        if (arc->GetArchiveProperty(kpidWarningFlags, &warning) == S_OK && warning.num())
            CHECK(job.check(9, 0, warning.num()));
        if (job.asked)
            CHECK(job.check(8));
        Value comment, physical;
        if (arc->GetArchiveProperty(kpidComment, &comment) == S_OK && comment.vt != VT_EMPTY)
            CHECK(job.check(10));
        if (arc->GetArchiveProperty(kpidPhySize, &physical) == S_OK && physical.num() &&
            physical.num() != source->offsets.back())
            CHECK(job.check(10));
        D count = 0;
        CHECK(arc->GetNumberOfItems(&count));
        if (count > 2000000)
            return job.fail(8);
        if (r.mode == 0) {
            CHECK(job.check(1, 0, count));
            return list(job, arc.p, count);
        }
        if (r.mode == 1 || r.mode == 2) {
            Owned<Extract> cb(new Extract(job));
            std::vector<D> indices;
            for (D i = 0; i < r.count; i++)
                indices.push_back(r.items[i].index);
            return arc->Extract(indices.empty() ? nullptr : indices.data(),
                                indices.empty() ? D(-1) : D(indices.size()), r.mode == 2, cb.p);
        }
        CHECK(arc->QueryInterface(IID_IOutArchive, writer.put()));
    } else {
        CHECK(create(&handler, &IID_IOutArchive, writer.put()));
        CHECK(settings(job, writer.p));
    }
    Owned<Output> dest(new Output(job, r.target, INT64_MAX));
    if (!dest->file.valid())
        return job.io();
    CHECK(dest->register_file(UINT32_MAX));
    Owned<Update> cb(new Update(job));
    CHECK(writer->UpdateItems(dest.p, r.count, cb.p));
    if (!FlushFileBuffers(dest->file.h))
        return job.io();
    return S_OK;
}
}
extern "C" int taba_seven(const Request *req, D *index) noexcept {
    // Absolute path only. Never let a document directory participate in DLL resolution.
    auto library = LoadLibraryExW(req->dll, nullptr,
                                  LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!library)
        return 6;
    auto factory = reinterpret_cast<Factory>(GetProcAddress(library, "CreateObject"));
    int code = 6;
    if (factory) {
        try {
            Job job{*req};
            code = job.result(execute(job, factory));
            *index = job.bad;
        } catch (...) {
            code = 8;
        }
    }
    FreeLibrary(library);
    return code;
}
