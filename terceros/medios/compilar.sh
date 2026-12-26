#!/usr/bin/env bash
# Compila medios.dll: FFmpeg y dav1d recortados a los formatos que admite la app, sin red.
# Uso, desde una consola con las herramientas de Visual Studio 2022 y Git Bash:
#   compilar.sh <carpeta de trabajo>
# Esa carpeta debe tener src/ffmpeg-*, src/dav1d-*, nasm/, meson/ (ver ORIGEN.md), y en el
# PATH deben estar python, ninja y make.
set -euo pipefail
aqui=$(cd "$(dirname "$0")" && pwd)
base=$(cd "$1" && pwd)
export PATH="$(dirname "$(find "$base/nasm" -name nasm.exe)"):$PATH"
command -v make >/dev/null || make() { mingw32-make "$@"; }
hilos=$(($(nproc) > 4 ? $(nproc) - 2 : 2))
listo="$base/listo"
mkdir -p "$listo" "$base/obra/dav1d"
# Sin esto, los programas guardarían la ruta de cada archivo compilado.
CL="/d1trimfile:$(cygpath -w "$base/obra/ffmpeg")\\"
export CL
seguro="-guard:cf -GS -Brepro -MT -O2"

if [ ! -f "$listo/dav1d.lib" ]; then
    cat >"$base/meson.py" <<'P'
import pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "meson"))
from mesonbuild.mesonmain import main
sys.exit(main())
P
    python "$base/meson.py" setup --wipe "$base/obra/dav1d" "$base"/src/dav1d-* \
        --default-library=static --buildtype=release -Db_vscrt=mt -Dc_args="-guard:cf -Brepro" \
        -Denable_tools=false -Denable_tests=false >"$base/dav1d.log" 2>&1
    ninja -C "$base/obra/dav1d" -j "$hilos" >>"$base/dav1d.log" 2>&1
    cp "$base/obra/dav1d/src/libdav1d.a" "$listo/dav1d.lib"
    rm -rf "$listo/include" && mkdir "$listo/include"
    cp -r "$base"/src/dav1d-*/include/dav1d "$listo/include/"
    cp -r "$base"/obra/dav1d/include/dav1d/*.h "$listo/include/dav1d/" 2>/dev/null || true
fi

# FFmpeg pregunta por dav1d con pkg-config, que Windows no trae.
cat >"$base/pkg-config" <<'P'
#!/bin/sh
for a in "$@"; do case "$a" in
--version) echo 1.0 ;;
--cflags) echo "-I../../listo/include" ;;
--libs) echo "-L../../listo dav1d.lib" ;;
--modversion) echo 1.5.5 ;;
esac; done
exit 0
P
chmod +x "$base/pkg-config"

lista() { local que=$1 x; shift; for x in "$@"; do echo "--enable-$que=$x"; done; }
if [ ! -f "$base/obra/ffmpeg/ffbuild/config.mak" ]; then
    # Se compila dentro de una copia: así ninguna ruta del ordenador acaba en el programa.
    rm -rf "$base/obra/ffmpeg" && cp -r "$base"/src/ffmpeg-* "$base/obra/ffmpeg"
    (cd "$base/obra/ffmpeg" && ./configure \
        --toolchain=msvc --arch=x86_64 --target-os=win64 --disable-everything --disable-autodetect \
        --disable-programs --disable-doc --disable-network --disable-avdevice --disable-avfilter \
        --disable-debug --enable-static --disable-shared --disable-hwaccels \
        --enable-libdav1d --pkg-config=../../pkg-config --extra-cflags="$seguro" \
        $(lista demuxer avi asf mov matroska mpegps mpegts mpegvideo ogg aac mp3 wav w64 flac) \
        $(lista decoder h264 hevc vp8 vp9 libdav1d mpeg1video mpeg2video mpeg4 msmpeg4v1 msmpeg4v2 \
            msmpeg4v3 wmv1 wmv2 wmv3 vc1 mss1 mss2 h263 h263i h263p flv vp6 vp6a theora mjpeg \
            rawvideo cinepak indeo3 indeo5 msvideo1 msrle huffyuv ffvhuff ffv1 dvvideo svq1 svq3 \
            qtrle prores) \
        $(lista decoder aac aac_latm mp1 mp2 mp3 ac3 eac3 dca truehd mlp flac alac vorbis opus \
            wmav1 wmav2 wmapro wmalossless wmavoice amrnb amrwb adpcm_ms adpcm_ima_wav adpcm_ima_qt \
            gsm_ms pcm_u8 pcm_s8 pcm_s16le pcm_s16be pcm_s24le pcm_s24be pcm_s32le pcm_s32be \
            pcm_f32le pcm_f32be pcm_f64le pcm_alaw pcm_mulaw pcm_bluray pcm_dvd) \
        $(lista parser h264 hevc vp8 vp9 av1 mpegvideo mpeg4video vc1 h263 mjpeg aac \
            aac_latm mpegaudio ac3 dca mlp flac vorbis opus) \
        >"$base/configure.log" 2>&1) || { tail -20 "$base/configure.log" "$base/obra/ffmpeg/ffbuild/config.log"; exit 1; }
fi
# Las listas de dependencias solo sirven para volver a compilar tras un cambio.
(cd "$base/obra/ffmpeg" && make -j "$hilos" CCDEP= CXXDEP= ASDEP= HOSTCCDEP= >"$base/ffmpeg.log" 2>&1) || { grep -iE "error|\*\*\*" "$base/ffmpeg.log" | head -20; exit 1; }
[ -f "$aqui/medios.c" ] || exit 0
cd "$base/obra/ffmpeg"
cl -nologo $seguro -W3 -LD -I. "$(cygpath -m "$aqui/medios.c")" -Fo:medios.obj -Fe:medios.dll \
    libavformat/avformat.lib libavcodec/avcodec.lib libswscale/swscale.lib libswresample/swresample.lib libavutil/avutil.lib \
    ../../listo/dav1d.lib bcrypt.lib user32.lib ole32.lib \
    -link -guard:cf -DYNAMICBASE -HIGHENTROPYVA -NXCOMPAT -Brepro -DEPENDENTLOADFLAG:0x800 -OPT:REF -OPT:ICF
cp medios.dll "$aqui/medios.dll"
sha256sum medios.dll
