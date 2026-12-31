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
#ifdef _WIN32
#else
#include <cerrno>
#include <cstdlib>
#include <dlfcn.h>
#include <fcntl.h>
#include <string>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#endif

#ifndef STG_E_SEEKERROR
#define STG_E_SEEKERROR ((HRESULT)0x80030019L)
#endif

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
    D algorithm, threads, solid;
    // Native volume sets (RAR) are never concatenated. The first member is the
    // archive stream and the remaining ones are handed out one by one through
    // IArchiveOpenVolumeCallback.
    D volume_count;
    W volume_base;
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
#ifdef _WIN32
        auto c = GetLastError();
        return fail(c == ERROR_DISK_FULL                                         ? 15
                    : (c == ERROR_ACCESS_DENIED || c == ERROR_SHARING_VIOLATION) ? 14
                                                                                 : 10);
#else
        int c = errno;
        return fail((c == ENOSPC
#ifdef EDQUOT
                     || c == EDQUOT
#endif
                         )                                           ? 15
                    : (c == EACCES || c == EPERM || c == EBUSY || c == EROFS) ? 14
                                                                              : 10);
#endif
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
#ifdef _WIN32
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
#else
static bool path_utf8(W wide, std::string &out) {
    if (!wide)
        return false;
    out.clear();
    for (const wchar_t *p = wide; *p; ++p) {
        uint32_t c = (uint32_t)*p;
        if (c == 0 || c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff))
            return false;
        if (c < 0x80) {
            out.push_back((char)c);
        } else if (c < 0x800) {
            out.push_back((char)(0xc0 | (c >> 6)));
            out.push_back((char)(0x80 | (c & 0x3f)));
        } else if (c < 0x10000) {
            out.push_back((char)(0xe0 | (c >> 12)));
            out.push_back((char)(0x80 | ((c >> 6) & 0x3f)));
            out.push_back((char)(0x80 | (c & 0x3f)));
        } else {
            out.push_back((char)(0xf0 | (c >> 18)));
            out.push_back((char)(0x80 | ((c >> 12) & 0x3f)));
            out.push_back((char)(0x80 | ((c >> 6) & 0x3f)));
            out.push_back((char)(0x80 | (c & 0x3f)));
        }
    }
    return true;
}
static U filetime_of(const struct timespec &t) {
    const Int64 epoch = 11644473600LL;
    Int64 sec = (Int64)t.tv_sec + epoch;
    if (sec < 0)
        return 0;
    return (U)sec * 10000000ULL + (U)t.tv_nsec / 100ULL;
}
struct Handle {
    int fd;
    Handle(W path, bool output) : fd(-1) {
        std::string p;
        if (!path_utf8(path, p))
            return;
        if (output)
            fd = ::open(p.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0666);
        else
            fd = ::open(p.c_str(), O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    }
    Handle(Handle &&other) noexcept : fd(other.fd) { other.fd = -1; }
    Handle(const Handle &) = delete;
    ~Handle() {
        if (valid())
            ::close(fd);
    }
    bool valid() const { return fd >= 0; }
};
#endif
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
#ifdef _WIN32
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
#else
        struct stat st{};
        if (::fstat(file.fd, &st) != 0)
            return job.io();
        if (!S_ISREG(st.st_mode))
            return job.fail(11);
        U n = (U)st.st_size;
        U file_index = (U)st.st_ino;
        D volume = (D)((U)st.st_dev & 0xffffffffu);
        U mtime = filetime_of(st.st_mtim);
        // Linux sources may arrive without an identity when the caller could
        // not sample one. Keep strict verification whenever an id is present.
        bool identified = expected.file_index != 0 || expected.volume != 0;
        if (n != expected.size ||
            (identified && (file_index != expected.file_index || volume != expected.volume)) ||
            (expected.mtime && mtime != expected.mtime))
            return job.fail(12);
#endif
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
#ifdef _WIN32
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
#else
        size_t want = (size_t)std::min<U>({(U)size, offsets[index + 1] - pos, 262144});
        ssize_t read;
        do {
            read = ::pread(files[index].fd, data, want, (off_t)(pos - offsets[index]));
        } while (read < 0 && errno == EINTR);
        if (read < 0)
            return job.io();
        if (!read)
            return job.fail(10);
        pos += (U)read;
        if (done)
            *done = (D)read;
        return job.check(source ? 4 : 5, 0, (U)read);
#endif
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
#ifdef _WIN32
        BY_HANDLE_FILE_INFORMATION info{};
        if (!GetFileInformationByHandle(file.h, &info))
            return job.io();
        U index = (U(info.nFileIndexHigh) << 32) | info.nFileIndexLow;
        if (job.r.created(job.r.user, slot, info.dwVolumeSerialNumber, index))
            return job.fail(12);
#else
        struct stat st{};
        if (::fstat(file.fd, &st) != 0)
            return job.io();
        U index = (U)st.st_ino;
        D volume = (D)((U)st.st_dev & 0xffffffffu);
        if (job.r.created(job.r.user, slot, volume, index))
            return job.fail(12);
#endif
        return S_OK;
    }
    HR Write(const void *data, D size, D *done) noexcept override {
        if (done)
            *done = 0;
        CHECK(job.check());
        if (pos > limit || limit - pos < size)
            return job.fail(8);
#ifdef _WIN32
        DWORD n = 0;
        if (!WriteFile(file.h, data, size, &n, nullptr))
            return job.io();
        pos += n;
        if (done)
            *done = n;
        return job.check(6, 0, n);
#else
        ssize_t n;
        do {
            n = ::write(file.fd, data, size);
        } while (n < 0 && errno == EINTR);
        if (n < 0)
            return job.io();
        if (!n && size)
            return job.fail(10);
        pos += (U)n;
        if (done)
            *done = (D)n;
        return job.check(6, 0, (U)n);
#endif
    }
    HR Seek(Int64 by, D origin, U *newpos) noexcept override {
        if (origin > 2)
            return STG_E_INVALIDFUNCTION;
#ifdef _WIN32
        LARGE_INTEGER to{}, at{};
        to.QuadPart = by;
        if (!SetFilePointerEx(file.h, to, &at, origin))
            return job.io();
        pos = at.QuadPart;
#else
        int whence = origin == 0 ? SEEK_SET : (origin == 1 ? SEEK_CUR : SEEK_END);
        off_t at = ::lseek(file.fd, (off_t)by, whence);
        if (at < 0)
            return job.io();
        pos = (U)at;
#endif
        if (newpos)
            *newpos = pos;
        return S_OK;
    }
    HR SetSize(U n) noexcept override {
        if (n > limit)
            return job.fail(8);
        auto old = pos;
        CHECK(Seek(n, 0, nullptr));
#ifdef _WIN32
        if (!SetEndOfFile(file.h))
            return job.io();
#else
        if (::ftruncate(file.fd, (off_t)n) != 0)
            return job.io();
#endif
        return Seek(old, 0, nullptr);
    }
};
// Compare the file name of a verified member with a name the backend asked
// for. Only exact matches are served, so the backend can never make the
// bridge open a file that was not checked by the caller.
static bool same_member(W path, const wchar_t *name) {
    if (!path || !name)
        return false;
    const wchar_t *base = path;
    for (const wchar_t *p = path; *p; ++p)
#ifdef _WIN32
        if (*p == L'/' || *p == L'\\')
#else
        if (*p == L'/')
#endif
            base = p + 1;
    for (const wchar_t *a = base, *b = name;; ++a, ++b) {
        if (*a != *b)
            return false;
        if (!*a)
            return true;
    }
}
struct Open final : IArchiveOpenCallback, ICryptoGetTextPassword, IArchiveOpenVolumeCallback {
    Job &job;
    explicit Open(Job &j) : job(j) {}
    REFCOUNT
    QUERY(IArchiveOpenCallback)
    MORE(ICryptoGetTextPassword) MORE(IArchiveOpenVolumeCallback) END_QUERY
    HR SetTotal(const U *, const U *) noexcept override {
        return job.check();
    }
    HR SetCompleted(const U *, const U *) noexcept override { return job.check(); }
    HR CryptoGetTextPassword(BSTR *pass) noexcept override { return job.password(pass); }
    // The backend asks for the base name of the volume set.
    HR GetProperty(PROPID id, PROPVARIANT *value) noexcept override {
#ifdef _WIN32
        PropVariantInit(value);
#else
        std::memset(value, 0, sizeof(*value));
        value->vt = VT_EMPTY;
#endif
        if (id == kpidName && job.r.volume_base) {
            value->vt = VT_BSTR;
            value->bstrVal = SysAllocString(job.r.volume_base);
            if (!value->bstrVal)
                return E_OUTOFMEMORY;
        }
        return S_OK;
    }
    // Only members that the caller verified are served. The name the backend
    // asks for must match one of them exactly.
    HR GetStream(const wchar_t *name, IInStream **inStream) noexcept override {
        if (inStream)
            *inStream = nullptr;
        if (!name || !inStream || !job.r.volume_base)
            return S_FALSE;
        const auto &r = job.r;
        for (D i = 0; i < r.volume_count; i++) {
            const FileSpec &member = r.parts[i];
            if (!same_member(member.disk, name))
                continue;
            try {
                Owned<Input> file(new Input(job, false));
                const auto hr = file->add(member);
                if (hr != S_OK)
                    return hr;
                file->AddRef();
                *inStream = file.p;
                return S_OK;
            } catch (...) {
                return E_OUTOFMEMORY;
            }
        }
        return S_FALSE;
    }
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
static bool same_path(const wchar_t *left, const wchar_t *right) {
    if (!left || !right)
        return left == right;
    for (;; ++left, ++right) {
        const bool left_sep = *left == L'/' || *left == L'\\';
        const bool right_sep = *right == L'/' || *right == L'\\';
        if (left_sep != right_sep || (!left_sep && *left != *right))
            return false;
        if (!*left)
            return true;
    }
}
struct Update final : IArchiveUpdateCallback, ICryptoGetTextPassword2, ICryptoGetTextPassword {
    Job &job;
    IInArchive *const original; // Borrowed for the synchronous UpdateItems call.
    Update(Job &j, IInArchive *source) : job(j), original(source) {}
    bool empty_replacement(const Item &it) const noexcept {
        return job.r.mode == 7 && it.index != D(-1) && (it.dir & 2) && it.file.size == 0;
    }
    bool renamed(const Item &it) const noexcept {
        if (job.r.mode != 4 || it.index == D(-1) || !original || !it.path)
            return false;
#ifdef _WIN32
        PROPVARIANT old;
        PropVariantInit(&old);
#else
        PROPVARIANT old{};
        old.vt = VT_EMPTY;
#endif
        const HRESULT hr = original->GetProperty(it.index, kpidPath, &old);
        const bool same = hr == S_OK && old.vt == VT_BSTR && same_path(old.bstrVal, it.path);
#ifdef _WIN32
        PropVariantClear(&old);
#else
        if (old.vt == VT_BSTR)
            SysFreeString(old.bstrVal);
#endif
        return !same;
    }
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
        // Mode 7 mixes exact retained indices, new records and data-only
        // replacements. Preserve old properties when changing only a stream.
        const auto &item = job.r.items[i];
        const bool fresh = job.r.mode == 3 || (job.r.mode == 7 && item.index == D(-1));
        const bool replace = job.r.mode == 7 && (item.dir & 2) != 0;
        const bool rename = renamed(item);
        if (data)
            *data = fresh || replace;
        // For empty files 7z copies the entire old record if newProps is
        // false, including its stream flag, length and CRC. Rebuild that
        // record from the original metadata and the new zero size instead.
        if (props)
            *props = fresh || rename || empty_replacement(item);
        if (old)
            *old = fresh ? D(-1) : job.r.items[i].index;
        return job.check();
    }
    HR GetProperty(D i, PROPID id, PROPVARIANT *v) noexcept override {
        if (i >= job.r.count)
            return E_INVALIDARG;
        auto &it = job.r.items[i];
#ifdef _WIN32
        PropVariantInit(v);
#else
        std::memset(v, 0, sizeof(*v));
        v->vt = VT_EMPTY;
#endif
        if ((empty_replacement(it) &&
             (id == kpidPath || id == kpidAttrib || id == kpidCTime || id == kpidATime || id == kpidMTime)) ||
            (renamed(it) &&
             (id == kpidAttrib || id == kpidCTime || id == kpidATime || id == kpidMTime)))
            return original->GetProperty(it.index, id, v);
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
            v->boolVal = (id == kpidIsDir && (it.dir & 1)) ? VARIANT_TRUE : VARIANT_FALSE;
            break;
        case kpidSize:
            v->vt = VT_UI8;
            v->uhVal.QuadPart = it.file.size;
            break;
        case kpidAttrib:
            v->vt = VT_UI4;
            v->ulVal = (it.dir & 1) ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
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
        if ((it.dir & 1) || (job.r.mode != 3 && !(job.r.mode == 7 && (it.dir & 2))))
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
#ifdef _WIN32
    Value() { PropVariantInit(this); }
    ~Value() { PropVariantClear(this); }
#else
    Value() {
        vt = VT_EMPTY;
        wReserved1 = wReserved2 = wReserved3 = 0;
        bstrVal = nullptr;
    }
    ~Value() {
        if (vt == VT_BSTR)
            SysFreeString(bstrVal);
        vt = VT_EMPTY;
        bstrVal = nullptr;
    }
#endif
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
        // 单流 handler 可以没有名称。目录容器仍由 Rust 回调拒绝空路径。
        if (!row.path && path.vt != VT_EMPTY)
            return job.fail(11);
        row.path_len = row.path ? SysStringLen(path.bstrVal) : 0;
        auto number = [&](PROPID id, U other = 0) -> U {
            Value v;
            if (arc->GetProperty(i, id, &v) != S_OK)
                return other;
            return v.num(other);
        };
        // Solid NSIS reports distance to the next compressed record as
        // EstimatedSize. It can include unrelated padding. Never publish
        // this estimate as an exact length or use it for integrity checks.
        row.size = (job.r.format == 9 && number(kpidSolid))
                       ? UINT64_MAX : number(kpidSize, UINT64_MAX);
        row.packed = number(kpidPackSize, UINT64_MAX);
        row.mtime = number(kpidMTime);
        row.attributes = (D)number(kpidAttrib);
        row.ctime = number(kpidCTime);
        row.atime = number(kpidATime);
        Value comment;
        if (arc->GetProperty(i, kpidComment, &comment) == S_OK && comment.vt != VT_EMPTY)
            CHECK(job.check(11));
        if (number(kpidIsDir))
            row.flags |= 1;
        if (number(kpidEncrypted))
            row.flags |= 2;
        auto crc = number(kpidCRC, UINT64_MAX);
        if (crc != UINT64_MAX &&
            !(job.r.mode == 5 && (number(kpidSplitBefore) || number(kpidSplitAfter)))) {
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
D dictionary_exponent(D bytes) {
    D exponent = 0;
    while (bytes > 1) {
        bytes >>= 1;
        ++exponent;
    }
    return exponent;
}
HRESULT update_settings(Job &job, IOutArchive *arc) {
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
        key(L"s").boolean(false);
        key(L"0").text(r.level ? L"LZMA2" : L"Copy");
        if (r.dict)
            key(L"0d").u32(dictionary_exponent(r.dict));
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
HRESULT create_settings(Job &job, IOutArchive *arc) {
    const auto &r = job.r;
    if (r.format == 0xee)
        return S_OK;
    if (r.format == 0xef && r.threads > 1)
        return job.fail(7);
    Owned<ISetProperties> props;
    CHECK(arc->QueryInterface(IID_ISetProperties, props.put()));
    W keys[8];
    Value values[8];
    D n = 0;
    auto key = [&](W name) -> Value & {
        keys[n] = name;
        return values[n++];
    };
    key(L"x").u32(r.level);
    key(L"mt").u32(std::min<D>(32, std::max<D>(1, r.threads)));
    if (r.format == 1) {
        W method = r.level ? L"Deflate" : L"Copy";
        switch (r.algorithm) {
        case 1: method = L"Deflate"; break;
        case 2: method = L"Deflate64"; break;
        case 3: method = L"BZip2"; break;
        case 4: method = L"LZMA"; break;
        case 6: method = L"PPMd"; break;
        default: break;
        }
        key(L"m").text(method);
        if (r.password)
            key(L"em").text(L"AES256");
        key(L"cu").boolean(true);
    } else if (r.format == 7) {
        W method = r.level ? L"LZMA2" : L"Copy";
        switch (r.algorithm) {
        case 1: method = L"Deflate"; break;
        case 2: method = L"Deflate64"; break;
        case 3: method = L"BZip2"; break;
        case 4: method = L"LZMA"; break;
        case 5: method = L"LZMA2"; break;
        case 6: method = L"PPMd"; break;
        default: break;
        }
        key(L"s").boolean(r.solid != 0);
        key(L"0").text(method);
        if (r.dict)
            key(L"0d").u32(dictionary_exponent(r.dict));
        if (r.headers)
            key(L"he").boolean(true);
    } else if (r.format == 0xc && r.dict) {
        key(L"d").u32(dictionary_exponent(r.dict));
    }
    return props->SetProperties(keys, values, n);
}
HRESULT settings(Job &job, IOutArchive *arc) {
    return job.r.mode == 7 ? update_settings(job, arc) : create_settings(job, arc);
}
using Factory = HRESULT(WINAPI *)(const GUID *, const GUID *, void **);
// Ask the engine for the handlers it really has. The reader and the writer
// ask the same factory, so the answer matches the files this build opens.
std::uint64_t probe_formats(Factory create, const BYTE *formats, unsigned count) {
    std::uint64_t mask = 0;
    if (!formats || count > 21) return 0;
    for (unsigned i = 0; i < count; ++i) {
        GUID handler = {0x23170F69, 0x40C1, 0x278A, {0x10, 0, 0, 1, 0x10, formats[i], 0, 0}};
        Owned<IInArchive> reader;
        if (create(&handler, &IID_IInArchive, reader.put()) == S_OK && reader.p) {
            mask |= std::uint64_t(1) << i;
            Owned<IOutArchive> updater;
            if (reader->QueryInterface(IID_IOutArchive, updater.put()) == S_OK && updater.p)
                mask |= std::uint64_t(1) << (count + i);
        }
        Owned<IOutArchive> writer;
        if (create(&handler, &IID_IOutArchive, writer.put()) == S_OK && writer.p)
            mask |= std::uint64_t(1) << (count * 2 + i);
    }
    return mask;
}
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
        U start = 4u << 20;
        CHECK(arc->Open(source.p, &start, open.p));
        // Only explicit salvage may inspect the readable prefix. Never
        // expose its index to ordinary list/test/extract/update.
        const bool salvage = r.mode == 5 || r.mode == 6;
        if (r.volume_count) {
            // RAR 与 RAR5 将必需但缺失的后续卷记录在 kpidError。
            Value missing, used, first;
            if (arc->GetArchiveProperty(kpidError, &missing) == S_OK &&
                missing.vt == VT_BSTR && missing.bstrVal && missing.bstrVal[0]) {
                if (!salvage) return job.fail(16);
                CHECK(job.check(9, 0, 1ULL << 32));
            }
            if (arc->GetArchiveProperty(kpidVolumeIndex, &first) == S_OK && first.num())
                return job.fail(16);
            if (arc->GetArchiveProperty(kpidNumVolumes, &used) == S_OK && used.num() &&
                used.num() != r.volume_count)
                return job.fail(17);
        }
        Value err;
        if (arc->GetArchiveProperty(kpidErrorFlags, &err) == S_OK && err.num()) {
            if (!salvage || job.asked) return job.fail(job.asked ? 3 : 4);
            CHECK(job.check(9, 0, err.num()));
        }
        Value warning;
        if (arc->GetArchiveProperty(kpidWarningFlags, &warning) == S_OK && warning.num())
            CHECK(job.check(9, 0, warning.num()));
        if (job.asked)
            CHECK(job.check(8));
        Value solid;
        if (r.format == 7 && arc->GetArchiveProperty(kpidSolid, &solid) == S_OK && solid.num())
            CHECK(job.check(12));
        Value comment, physical;
        if (arc->GetArchiveProperty(kpidComment, &comment) == S_OK && comment.vt != VT_EMPTY)
            CHECK(job.check(11));
        if (arc->GetArchiveProperty(kpidPhySize, &physical) == S_OK && physical.num() &&
            physical.num() != source->offsets.back())
            CHECK(job.check(10));
        D count = 0;
        CHECK(arc->GetNumberOfItems(&count));
        if (count > 2000000)
            return job.fail(8);
        if (r.mode == 0 || r.mode == 5) {
            CHECK(job.check(1, 0, count));
            return list(job, arc.p, count);
        }
        if (r.mode == 1 || r.mode == 2 || r.mode == 6) {
            Owned<Extract> cb(new Extract(job));
            std::vector<D> indices;
            for (D i = 0; i < r.count; i++)
                indices.push_back(r.items[i].index);
            return arc->Extract(indices.empty() ? nullptr : indices.data(),
                                indices.empty() ? D(-1) : D(indices.size()), r.mode == 2, cb.p);
        }
        CHECK(arc->QueryInterface(IID_IOutArchive, writer.put()));
        if (r.mode == 7)
            CHECK(settings(job, writer.p));
    } else {
        CHECK(create(&handler, &IID_IOutArchive, writer.put()));
        CHECK(settings(job, writer.p));
        if ((r.format == 0xef || r.format == 2 || r.format == 0xc || r.format == 0xe) &&
            r.count != 1)
            return job.fail(7);
    }
    Owned<Output> dest(new Output(job, r.target, INT64_MAX));
    if (!dest->file.valid())
        return job.io();
    CHECK(dest->register_file(UINT32_MAX));
    Owned<Update> cb(new Update(job, arc.p));
    CHECK(writer->UpdateItems(dest.p, r.count, cb.p));
#ifdef _WIN32
    if (!FlushFileBuffers(dest->file.h))
        return job.io();
#else
    if (::fsync(dest->file.fd) != 0)
        return job.io();
#endif
    return S_OK;
}
}
#ifdef _WIN32
extern "C" std::uint64_t taba_probe(const wchar_t *path, const BYTE *formats, unsigned count) noexcept {
    if (!path || !path[0]) return 0;
    // Load the exact absolute path chosen by the caller; never search the
    // current directory or the library path.
    auto library = LoadLibraryExW(path, nullptr,
                                  LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!library) return 0;
    std::uint64_t mask = 0;
    auto create = reinterpret_cast<Factory>(GetProcAddress(library, "CreateObject"));
    if (create) mask = probe_formats(create, formats, count) | (std::uint64_t(1) << 63);
    FreeLibrary(library);
    return mask;
}
#else
extern "C" std::uint64_t taba_probe(const char *path, const BYTE *formats, unsigned count) noexcept {
    if (!path || path[0] != '/') return 0;
    void *library = ::dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!library) return 0;
    std::uint64_t mask = 0;
    auto create = reinterpret_cast<Factory>(::dlsym(library, "CreateObject"));
    if (create) mask = probe_formats(create, formats, count) | (std::uint64_t(1) << 63);
    ::dlclose(library);
    return mask;
}
#endif

extern "C" int taba_seven(const Request *req, D *index) noexcept {
#ifdef _WIN32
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
#else
    // Load the exact absolute path chosen by the caller; never search cwd or LD_LIBRARY_PATH.
    if (!req || !req->dll)
        return 6;
    std::string path;
    if (!path_utf8(req->dll, path) || path.empty() || path[0] != '/')
        return 6;
    void *library = ::dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!library)
        return 6;
    auto factory = reinterpret_cast<Factory>(::dlsym(library, "CreateObject"));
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
    ::dlclose(library);
    return code;
#endif
}
