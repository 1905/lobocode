# Public GPU image with runtime, agent, and SSH. The default target is thin.
# Model chunks download at startup and are checked against the pinned catalog.
# Build and verify images on the authorized Linux build host.
# LLAMA_IMAGE comes from lobo-proto DEFAULT_LLAMA_IMAGE.
ARG LLAMA_IMAGE

FROM rust:1.98.1-alpine AS build
ARG VERSION=dev
ARG GIT_SHA=none
ARG LLAMA_IMAGE
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo ./.cargo
COPY crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    LOBO_VERSION="$VERSION" cargo build -j 3 --release --locked -p lobo-agent --target x86_64-unknown-linux-musl && \
    mkdir -p /out && cp target/x86_64-unknown-linux-musl/release/lobo-agent /out/lobo-agent
RUN printf '{"version":"%s","git_sha":"%s","built_by":"manual","llama_image":"%s"}\n' \
      "$VERSION" "$GIT_SHA" "$LLAMA_IMAGE" > /out/release.json

# Extract only the ldd-verified llama-server binaries and CUDA/NCCL runtime
# libraries from LLAMA_IMAGE, omitting ~1.78 GB of unused CUDA math/image libs
# (libcusparse, libcusolver, libnpp*, libcufft, libcurand, libnvrtc*, libnvJitLink,
# libnvjpeg), ~725 MB of ffmpeg/X11 packages, unused CLI impl .so files, and the
# retired cloudflared binary.
FROM ${LLAMA_IMAGE} AS llama
RUN mkdir -p /slim/app /slim/cuda /slim/syslib && \
    cp -a /app/llama-server \
          /app/libllama-server-impl.so \
          /app/libllama-common.so* \
          /app/libllama.so* \
          /app/libmtmd.so* \
          /app/libggml.so* \
          /app/libggml-base.so* \
          /app/libggml-cuda.so \
          /app/libggml-cpu-*.so \
          /slim/app/ && \
    cp -a /usr/local/cuda/lib64/libcudart.so* \
          /usr/local/cuda/lib64/libcublas.so* \
          /usr/local/cuda/lib64/libcublasLt.so* \
          /slim/cuda/ && \
    cp -a /usr/lib/x86_64-linux-gnu/libnccl.so* /slim/syslib/

FROM ubuntu:24.04 AS thin
USER root
ENV PATH="/usr/local/cuda/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
    LD_LIBRARY_PATH="/usr/local/nvidia/lib64:/usr/local/nvidia/lib:/usr/local/cuda/lib64" \
    NVIDIA_VISIBLE_DEVICES="all" \
    NVIDIA_DRIVER_CAPABILITIES="compute,utility" \
    NVIDIA_REQUIRE_CUDA="cuda>=12.8" \
    CUDA_VERSION="12.8.1"
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        openssh-server ca-certificates curl jq libgomp1 libssl3t64 \
    && rm -f /etc/ssh/ssh_host_* \
    && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd /app /usr/local/cuda/lib64
COPY --from=llama /slim/app/ /app/
COPY --from=llama /slim/cuda/ /usr/local/cuda/lib64/
COPY --from=llama /slim/syslib/ /usr/lib/x86_64-linux-gnu/
RUN printf '%s\n' /usr/local/cuda/lib64 /app > /etc/ld.so.conf.d/lobo-cuda.conf && ldconfig
COPY --from=build /out/lobo-agent /lobo/lobo-agent
COPY --from=build /out/release.json /lobo/release.json
COPY --chmod=755 docker/pod/start.sh /lobo/start
WORKDIR /app
EXPOSE 2222/tcp
ENTRYPOINT ["/lobo/start"]
