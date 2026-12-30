---
id: flynnos-preview
kind: command
summary: Makes previews of stored files in a locked-down process, so a harmful file cannot touch your data
spec_hash: f7c5cac68b644735
---

# flynnos-preview

FlynnOS shows a small picture, a list of contents or the text of a stored file. Opening an unknown file is risky, so that work happens in separate programs that are not the service itself. `flynnos-previewd` is the small service that waits for requests. For each one it starts `flynnos-preview`, which locks itself down before reading a byte: it cannot open files, use the network or start programs. It gets the file as its input and answers with one line of JSON.

It makes picture thumbnails, lists what is inside zip and tar files, and, when the PDF library is installed, gives a PDF's page count, first page picture and first text. Without that library a PDF answers `deferred`. It works on Linux only. You do not normally run either program yourself.

## Commands

### flynnos-previewd

Serves previews. `--socket` names where to listen when the system did not hand it a socket, `--worker` names the worker program (by default the `flynnos-preview` next to it) and `--pdfium` the PDF library, which must pass its checks or the service does not start.

Changes: it keeps nothing of your files. It only makes its socket.

```
flynnos-previewd --socket /run/flynnos/preview.sock
```

### flynnos-previewd --ask

Asks a running preview service for one preview and prints the answer, as a quick test. It takes the socket, the file and the file's type. It exits 0 for a final answer and 1 for a failure.

Changes: nothing, it only looks.

```
flynnos-previewd --ask /run/flynnos/preview.sock photo.jpg image/jpeg
```

### flynnos-preview

The worker. The service starts it for one file, given as its input, with `--media` for the file's type. It exits 2 for wrong options and 3 when it cannot lock itself down, which also happens on a system other than Linux.

Changes: nothing, it only reads its input.

```
flynnos-preview --media image/jpeg < photo.jpg
```

## See also

- [attach](../plan-op/attach.md): how a file gets onto a record
