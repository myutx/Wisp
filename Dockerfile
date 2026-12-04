FROM rust:1-bookworm AS build
WORKDIR /wisp
COPY . .
RUN cargo build --release --locked -p wisp-gallery

# One image runs the gallery website, the upload endpoint and their setup.
FROM python:3.13-slim-bookworm
RUN pip install --no-cache-dir --disable-pip-version-check "asyncssh==2.24.2" \
    && install -d -o 10001 -g 10001 -m 755 /config \
    && install -d -o 10001 -g 10001 -m 700 /data /keys
COPY --from=build /wisp/target/release/wisp-gallery /usr/local/bin/wisp-gallery
COPY deploy/wisp-docker.py deploy/wisp-sftp.py /usr/local/lib/wisp/
USER 10001:10001
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
EXPOSE 8080 2222
ENTRYPOINT ["python3", "/usr/local/lib/wisp/wisp-docker.py"]
CMD ["gallery"]
