# 0016. Announcement images are served by the control plane

Status: proposed
Date: 2026-12-07

## Context
An announcement can carry a header image (`docs/specs/announcements-v2.md`). The console shows it in an `<img>`, which cannot send the bearer token every other route asks for. The only object store the control plane has is the RustFS that holds customer backups, published at `s3.autharie.fr`.

## Decision
Images go to a bucket of their own, `ANNOUNCEMENT_IMAGE_BUCKET`, in the same store and with the same credentials as the archives. The bucket has no public policy. The control plane reads the object and answers it at `GET /announcement-images/{key}`, without authentication.

The key is the secret: 128 random bits, generated on every upload and never reused, so the answer carries `Cache-Control: public, max-age=31536000, immutable`. The content type is read from the first bytes of the image (PNG, JPEG or WebP, 2 MB at most), on upload and again on every read, and the answer carries `X-Content-Type-Options: nosniff`.

The object replaced by a new upload, or left by a removed image or a deleted announcement, is deleted after the row change is committed. If that deletion fails it is logged and the object stays.

## Alternatives rejected
- A public bucket: the same store holds backups, and one policy mistake would expose archives.
- Presigned URLs: they need the public S3 endpoint in the control plane's configuration, and they expire inside answers the console caches.
- An authenticated route: an `<img>` sends no `Authorization` header, so the console would have to fetch each image and build a blob URL.
- The archive bucket with a prefix: its lifecycle rule is rewritten on every start for backups, and public images would sit next to archives.
- Checking in the database that a key is still referenced on every read: it puts a query behind an unauthenticated route to hide an object that only exists when a deletion failed.

## Consequences
- Gains: no bucket policy to get wrong, no S3 endpoint in the console, images cached for good by browsers.
- Costs: image bytes cross the control plane; a draft's image is readable by whoever holds its key; an object whose deletion failed stays readable under its old key until someone removes it from the bucket.
- What becomes harder: moving images behind a CDN means changing `image_path`, which the console reads as relative to the API root.
