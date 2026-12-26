/* Puente entre el visor aislado y FFmpeg: abre un archivo y entrega imágenes BGRA o sonido.
 * Es la única puerta a FFmpeg. El archivo llega por una función de lectura: aquí no se abre
 * ninguna ruta ni dirección, y cualquier intento de FFmpeg de abrir otra se rechaza. */
#include "libavcodec/avcodec.h"
#include "libavformat/avformat.h"
#include "libavutil/channel_layout.h"
#include "libavutil/cpu.h"
#include "libavutil/display.h"
#include "libavutil/imgutils.h"
#include "libavutil/mem.h"
#include "libavutil/pixdesc.h"
#include "libavutil/time.h"
#include "libswresample/swresample.h"
#include "libswscale/swscale.h"
#include <math.h>
#include <string.h>

#define PUBLICA __declspec(dllexport)
#define LADO_MAX 4096
#define PIXELES_FOTO 205000000LL
#define PIXELES_VIDEO (8192LL * 8192)
#define RITMO 48000
#define CANALES 2
/* Un archivo dañado podría no dar nunca nada: se limita la espera. */
#define ESPERA_US 5000000

enum { VIDEO, SONIDO, FOTO };
enum { NO, SI, FALTA_CODEC };
/* Resultados de todas las funciones. */
enum { FIN, HECHO, NO_VALIDO = -1, SIN_CODEC = -2, GRANDE = -3 };

typedef int32_t (*Leer)(void *yo, uint64_t desde, uint8_t *b, int32_t n);
typedef struct Datos {
    int64_t duracion_ms;
    int32_t giro, video, audio;
} Datos;

typedef struct Medios {
    Leer leer;
    void *yo;
    int64_t pos, tam;
    AVFormatContext *f;
    AVIOContext *io;
    AVCodecContext *c;
    AVStream *s;
    AVPacket *p;
    AVFrame *cuadro, *salida, *foto;
    SwsContext *sws;
    SwrContext *swr;
    AVFrame *formato; /* el del último sonido convertido */
    int64_t buscar_ms, ultimo_ms;
    int agotado, alguno, saltado;
} Medios;

static int leer(void *yo, uint8_t *b, int n) {
    Medios *m = yo;
    int r = m->leer(m->yo, (uint64_t)m->pos, b, n);
    if (r < 0 || r > n) return AVERROR(EIO);
    if (r == 0) return AVERROR_EOF;
    m->pos += r;
    return r;
}

static int64_t ir(void *yo, int64_t a, int de) {
    Medios *m = yo;
    de &= ~AVSEEK_FORCE;
    if (de == AVSEEK_SIZE) return m->tam;
    if (de == SEEK_CUR) a += m->pos;
    else if (de == SEEK_END) a += m->tam;
    else if (de != SEEK_SET) return AVERROR(EINVAL);
    if (a < 0) return AVERROR(EINVAL);
    return m->pos = a;
}

static int nada_mas(AVFormatContext *f, AVIOContext **io, const char *d, int g, AVDictionary **o) {
    return AVERROR(EACCES);
}

PUBLICA void medios_cerrar(Medios *m) {
    if (!m) return;
    avcodec_free_context(&m->c);
    avformat_close_input(&m->f);
    if (m->io) av_freep(&m->io->buffer);
    avio_context_free(&m->io);
    av_packet_free(&m->p);
    av_frame_free(&m->cuadro);
    av_frame_free(&m->salida);
    av_frame_free(&m->foto);
    av_frame_free(&m->formato);
    sws_free_context(&m->sws);
    swr_free(&m->swr);
    av_free(m);
}

static int abrir_codec(const AVStream *s, AVCodecContext **sal, int hilos, int64_t pixeles) {
    const AVCodec *d = avcodec_find_decoder(s->codecpar->codec_id);
    AVCodecContext *c;
    if (!d) return SIN_CODEC;
    if (!(c = avcodec_alloc_context3(d))) return NO_VALIDO;
    c->pkt_timebase = s->time_base;
    c->max_pixels = pixeles;
    c->thread_count = hilos;
    if (avcodec_parameters_to_context(c, s->codecpar) < 0 || avcodec_open2(c, d, NULL) < 0) {
        avcodec_free_context(&c);
        return NO_VALIDO;
    }
    *sal = c;
    return HECHO;
}

/* Giro a la derecha, en grados, que pide el archivo. */
static int giro(const AVPacketSideData *l, int n) {
    const AVPacketSideData *d = av_packet_side_data_get(l, n, AV_PKT_DATA_DISPLAYMATRIX);
    double g;
    if (!d || d->size < 9 * sizeof(int32_t)) return 0;
    g = av_display_rotation_get((const int32_t *)d->data);
    if (!isfinite(g)) return 0;
    return ((int)lround(-g / 90) * 90 % 360 + 360) % 360;
}

/* La pista que se puede ver u oír; si ninguna, avisa de si falta el códec. */
static int elegir(AVFormatContext *f, enum AVMediaType t, AVStream **s) {
    const AVCodec *d = NULL;
    int i = av_find_best_stream(f, t, -1, -1, &d, 0), hay = 0;
    *s = NULL;
    if (i >= 0 && d && !(f->streams[i]->disposition & AV_DISPOSITION_ATTACHED_PIC)) {
        *s = f->streams[i];
        return SI;
    }
    for (unsigned k = 0; k < f->nb_streams; k++)
        hay |= f->streams[k]->codecpar->codec_type == t &&
               !(f->streams[k]->disposition & AV_DISPOSITION_ATTACHED_PIC);
    return hay ? FALTA_CODEC : NO;
}

/* Convierte `de` a BGRA con esas medidas, en `*a`. */
static int a_bgra(Medios *m, const AVFrame *de, AVFrame **a, int w, int h) {
    AVFrame *o = *a;
    if (!o || o->width != w || o->height != h) {
        av_frame_free(a);
        if (!(o = *a = av_frame_alloc())) return NO_VALIDO;
        o->format = AV_PIX_FMT_BGRA, o->width = w, o->height = h;
        if (av_frame_get_buffer(o, 0) < 0) {
            av_frame_free(a);
            return GRANDE;
        }
    }
    if (!m->sws) {
        if (!(m->sws = sws_alloc_context())) return NO_VALIDO;
        m->sws->threads = 4;
    }
    m->sws->flags = w < de->width || h < de->height ? SWS_AREA : SWS_BILINEAR;
    /* Solo cambia la forma de guardar el color, no el color. */
    o->color_range = AVCOL_RANGE_JPEG;
    o->colorspace = AVCOL_SPC_RGB;
    o->color_primaries = de->color_primaries;
    o->color_trc = de->color_trc;
    return sws_scale_frame(m->sws, o, de) < 0 ? NO_VALIDO : HECHO;
}

static void encajar(int64_t *w, int64_t *h, int64_t mw, int64_t mh) {
    int64_t a = *w, b = *h;
    if (a > mw) b = FFMAX(1, b * mw / a), a = mw;
    if (b > mh) a = FFMAX(1, a * mh / b), b = mh;
    *w = a, *h = b;
}

static void pegar(AVFrame *l, const AVFrame *t, int64_t x, int64_t y) {
    int64_t x0 = FFMAX(x, 0), y0 = FFMAX(y, 0);
    int64_t x1 = FFMIN(x + t->width, l->width), y1 = FFMIN(y + t->height, l->height);
    for (int64_t j = y0; j < y1 && x0 < x1; j++)
        memcpy(l->data[0] + j * l->linesize[0] + x0 * 4,
               t->data[0] + (j - y) * t->linesize[0] + (x0 - x) * 4, (size_t)(x1 - x0) * 4);
}

/* Decodifica la única imagen de un paquete. */
static int una(AVCodecContext *c, const AVPacket *p, AVFrame *f) {
    if (avcodec_send_packet(c, p) < 0 || avcodec_send_packet(c, NULL) < 0) return NO_VALIDO;
    return avcodec_receive_frame(c, f) < 0 ? NO_VALIDO : HECHO;
}

/* HEIC y AVIF: una imagen, o muchas teselas que forman una. */
static int abrir_foto(Medios *m, Datos *d) {
    const AVStreamGroup *g = NULL;
    const AVStreamGroupTileGrid *t = NULL;
    const AVStream *s = NULL;
    AVFrame *lienzo = NULL, *tesela = NULL;
    int r = NO_VALIDO, hechas = 0;
    for (unsigned i = 0; i < m->f->nb_stream_groups; i++) {
        const AVStreamGroup *n = m->f->stream_groups[i];
        if (n->type == AV_STREAM_GROUP_PARAMS_TILE_GRID && n->params.tile_grid &&
            (!g || n->disposition & AV_DISPOSITION_DEFAULT))
            g = n;
    }
    for (unsigned i = 0; i < m->f->nb_streams; i++) {
        const AVStream *n = m->f->streams[i];
        int64_t area = (int64_t)n->codecpar->width * n->codecpar->height;
        if (n->codecpar->codec_type != AVMEDIA_TYPE_VIDEO || n->disposition & AV_DISPOSITION_DEPENDENT) continue;
        if (!s || n->disposition & AV_DISPOSITION_DEFAULT ||
            (!(s->disposition & AV_DISPOSITION_DEFAULT) &&
             area > (int64_t)s->codecpar->width * s->codecpar->height))
            s = n;
    }
    /* La imagen principal manda; si no se declara, la formada por teselas. */
    if (g && !(g->disposition & AV_DISPOSITION_DEFAULT) && s && s->disposition & AV_DISPOSITION_DEFAULT) g = NULL;
    if (g) {
        t = g->params.tile_grid;
        d->giro = giro(t->coded_side_data, t->nb_coded_side_data);
        if (t->coded_width <= 0 || t->coded_height <= 0 || t->width <= 0 || t->height <= 0 ||
            t->horizontal_offset < 0 || t->vertical_offset < 0 ||
            (int64_t)t->horizontal_offset + t->width > t->coded_width ||
            (int64_t)t->vertical_offset + t->height > t->coded_height)
            return NO_VALIDO;
        if ((int64_t)t->coded_width * t->coded_height > PIXELES_FOTO) return GRANDE;
        if (!(lienzo = av_frame_alloc())) return NO_VALIDO;
        lienzo->format = AV_PIX_FMT_BGRA, lienzo->width = t->coded_width, lienzo->height = t->coded_height;
        if (av_frame_get_buffer(lienzo, 0) < 0) {
            av_frame_free(&lienzo);
            return GRANDE;
        }
        for (int j = 0; j < lienzo->height; j++)
            memset(lienzo->data[0] + (int64_t)j * lienzo->linesize[0], 255, (size_t)lienzo->width * 4);
    } else if (!s) {
        return NO_VALIDO;
    } else {
        d->giro = giro(s->codecpar->coded_side_data, s->codecpar->nb_coded_side_data);
    }
    while (av_read_frame(m->f, m->p) >= 0) {
        const AVStream *de = m->f->streams[m->p->stream_index];
        int usada = !g && de == s;
        for (unsigned i = 0; g && i < t->nb_tiles; i++)
            usada |= t->offsets[i].idx < g->nb_streams && g->streams[t->offsets[i].idx] == de;
        if (usada) {
            int q;
            avcodec_free_context(&m->c);
            q = abrir_codec(de, &m->c, g ? 1 : 0, PIXELES_FOTO);
            if (q == HECHO) q = una(m->c, m->p, m->cuadro);
            if (q == HECHO && g) q = a_bgra(m, m->cuadro, &tesela, m->cuadro->width, m->cuadro->height);
            if (q == HECHO) {
                hechas++;
                for (unsigned i = 0; g && i < t->nb_tiles; i++)
                    if (t->offsets[i].idx < g->nb_streams && g->streams[t->offsets[i].idx] == de)
                        pegar(lienzo, tesela, t->offsets[i].horizontal, t->offsets[i].vertical);
            } else if (!hechas) {
                r = q;
            }
        }
        av_packet_unref(m->p);
        if (usada && !g) break;
    }
    if (hechas) {
        AVFrame *o = g ? lienzo : m->cuadro;
        int64_t w, h;
        if (g) {
            o->data[0] += (int64_t)t->vertical_offset * o->linesize[0] + (int64_t)t->horizontal_offset * 4;
            o->width = t->width, o->height = t->height;
        }
        w = o->width, h = o->height;
        encajar(&w, &h, LADO_MAX, LADO_MAX);
        r = a_bgra(m, o, &m->foto, (int)w, (int)h);
    }
    av_frame_free(&lienzo);
    av_frame_free(&tesela);
    av_frame_unref(m->cuadro);
    avcodec_free_context(&m->c);
    return r;
}

/* Prepara el archivo desde el principio. */
static int abrir_formato(Medios *m) {
    m->pos = 0;
    if (avio_seek(m->io, 0, SEEK_SET) < 0 || !(m->f = avformat_alloc_context())) return NO_VALIDO;
    m->f->pb = m->io;
    m->f->flags |= AVFMT_FLAG_CUSTOM_IO;
    m->f->io_open = nada_mas;
    return avformat_open_input(&m->f, "", NULL, NULL) < 0 ? NO_VALIDO : HECHO;
}

static void solo_una(Medios *m) {
    for (unsigned i = 0; i < m->f->nb_streams; i++)
        if (m->f->streams[i] != m->s) m->f->streams[i]->discard = AVDISCARD_ALL;
}

PUBLICA int32_t medios_abrir(Leer funcion, void *yo, int64_t tam, int32_t que, Medios **sal, Datos *d) {
    Medios *m = av_mallocz(sizeof *m);
    uint8_t *b = av_malloc(1 << 16);
    AVStream *v, *a;
    int r = NO_VALIDO;
    *sal = NULL;
    memset(d, 0, sizeof *d);
    av_log_set_level(AV_LOG_QUIET);
    av_max_alloc(1 << 30);
    if (!m || !b) {
        av_free(b);
        av_free(m);
        return NO_VALIDO;
    }
    m->leer = funcion, m->yo = yo, m->tam = tam, m->buscar_ms = -1;
    if (!(m->io = avio_alloc_context(b, 1 << 16, 0, m, leer, NULL, ir))) {
        av_free(b);
        goto mal;
    }
    m->p = av_packet_alloc();
    m->cuadro = av_frame_alloc();
    m->formato = av_frame_alloc();
    if (!m->p || !m->cuadro || !m->formato || abrir_formato(m) != HECHO) goto mal;
    if (que == FOTO) {
        if ((r = abrir_foto(m, d)) != HECHO) goto mal;
        *sal = m;
        return HECHO;
    }
    if (avformat_find_stream_info(m->f, NULL) < 0) goto mal;
    d->video = elegir(m->f, AVMEDIA_TYPE_VIDEO, &v);
    d->audio = elegir(m->f, AVMEDIA_TYPE_AUDIO, &a);
    if (m->f->duration > 0) d->duracion_ms = m->f->duration / 1000;
    m->s = que == SONIDO ? a : v;
    if (m->s) {
        r = abrir_codec(m->s, &m->c, que == SONIDO ? 1 : FFMIN(av_cpu_count(), 8), PIXELES_VIDEO);
        if (r != HECHO && que == SONIDO) goto mal;
        if (r != HECHO) d->video = FALTA_CODEC;
        else if (que == VIDEO) d->giro = giro(m->s->codecpar->coded_side_data, m->s->codecpar->nb_coded_side_data);
    }
    r = d->video == FALTA_CODEC || d->audio == FALTA_CODEC ? SIN_CODEC : NO_VALIDO;
    if (que == SONIDO ? !m->c : !m->c && d->audio != SI) goto mal;
    solo_una(m);
    *sal = m;
    return HECHO;
mal:
    medios_cerrar(m);
    return r;
}

static int64_t momento(const Medios *m, int64_t t) {
    int64_t ms;
    if (t == AV_NOPTS_VALUE) return m->ultimo_ms;
    ms = av_rescale_q(t, m->s->time_base, (AVRational){1, 1000});
    if (m->f->start_time != AV_NOPTS_VALUE) ms -= m->f->start_time / 1000;
    return FFMAX(ms, 0);
}

static int volver_a_empezar(Medios *m);

/* Siguiente imagen o trozo de sonido ya decodificado, en `m->cuadro`. */
static int siguiente(Medios *m, int64_t limite) {
    while (av_gettime_relative() < limite) {
        int r = avcodec_receive_frame(m->c, m->cuadro);
        if (r == 0) return m->alguno = HECHO;
        if (r == AVERROR_EOF) return m->alguno ? FIN : NO_VALIDO;
        if (r != AVERROR(EAGAIN)) {
            if (m->agotado == 2) return m->alguno ? FIN : NO_VALIDO;
            if (m->agotado) m->agotado = 2;
        }
        if (m->agotado) continue;
        r = av_read_frame(m->f, m->p);
        if (r == AVERROR(EAGAIN)) continue;
        if (r < 0) {
            m->agotado = 1;
            avcodec_send_packet(m->c, NULL);
            continue;
        }
        /* Un trozo dañado se salta. */
        if (m->p->stream_index == m->s->index) {
            /* Tras un salto manda la hora del archivo. Si no la dice, no se sabe dónde se
               ha caído: se cuenta desde el principio. */
            if (m->saltado) {
                int64_t t = m->p->pts != AV_NOPTS_VALUE ? m->p->pts : m->p->dts;
                m->saltado = 0;
                if (t == AV_NOPTS_VALUE) {
                    av_packet_unref(m->p);
                    m->ultimo_ms = 0;
                    if (volver_a_empezar(m) != HECHO) return NO_VALIDO;
                    continue;
                }
                m->ultimo_ms = momento(m, t);
            }
            avcodec_send_packet(m->c, m->p);
        }
        av_packet_unref(m->p);
    }
    return NO_VALIDO;
}

PUBLICA int32_t medios_fotograma(Medios *m, uint8_t *b, uint64_t cabe, int32_t *ancho, int32_t *alto, int64_t *ms) {
    int64_t limite = av_gettime_relative() + ESPERA_US, w, h;
    AVRational p;
    int r;
    if (!m->c || !m->s || m->s->codecpar->codec_type != AVMEDIA_TYPE_VIDEO) return FIN;
    do {
        if ((r = siguiente(m, limite)) != HECHO) return r;
        *ms = m->ultimo_ms = momento(m, m->cuadro->best_effort_timestamp);
        if (m->cuadro->best_effort_timestamp == AV_NOPTS_VALUE) *ms = m->ultimo_ms += 40;
        /* Un salto cae en una imagen completa anterior: se avanza hasta la pedida. */
    } while (m->buscar_ms >= 0 && *ms + 20 < m->buscar_ms);
    m->buscar_ms = -1;
    w = m->cuadro->width, h = m->cuadro->height;
    p = av_guess_sample_aspect_ratio(m->f, m->s, m->cuadro);
    /* DVD y cámaras antiguas guardan puntos que no son cuadrados. */
    if (p.num > 0 && p.den > 0 && p.num != p.den && p.num / p.den < 5 && p.den / p.num < 5) {
        if (p.num > p.den) w = av_rescale(w, p.num, p.den);
        else h = av_rescale(h, p.den, p.num);
    }
    encajar(&w, &h, LADO_MAX, LADO_MAX);
    if (w <= 0 || h <= 0 || (uint64_t)(w * h * 4) > cabe) return GRANDE;
    r = a_bgra(m, m->cuadro, &m->salida, (int)w, (int)h);
    av_frame_unref(m->cuadro);
    if (r != HECHO) return r;
    av_image_copy_plane(b, (int)w * 4, m->salida->data[0], m->salida->linesize[0], (int)w * 4, (int)h);
    *ancho = (int32_t)w, *alto = (int32_t)h;
    return HECHO;
}

/* La foto, sin deformarla, para que quepa en esas medidas. */
PUBLICA int32_t medios_foto(Medios *m, uint8_t *b, uint64_t cabe, int32_t *ancho, int32_t *alto) {
    int64_t w, h;
    AVFrame *o = m->foto;
    int r;
    if (!o || *ancho <= 0 || *alto <= 0) return NO_VALIDO;
    w = o->width, h = o->height;
    encajar(&w, &h, *ancho, *alto);
    if ((uint64_t)(w * h * 4) > cabe) return GRANDE;
    if (w != o->width || h != o->height) {
        if ((r = a_bgra(m, o, &m->salida, (int)w, (int)h)) != HECHO) return r;
        o = m->salida;
    }
    av_image_copy_plane(b, (int)w * 4, o->data[0], o->linesize[0], (int)w * 4, (int)h);
    *ancho = (int32_t)w, *alto = (int32_t)h;
    return HECHO;
}

/* Sonido estéreo a 48 000 Hz. En `cuantos` entra lo que cabe y sale lo escrito. */
PUBLICA int32_t medios_sonido(Medios *m, float *b, int32_t *cuantos, int64_t *ms) {
    int64_t limite = av_gettime_relative() + ESPERA_US;
    int cabe = *cuantos, van = 0;
    *cuantos = 0;
    if (!m->c || !m->s || m->s->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) return NO_VALIDO;
    /* Un poco cada vez, para no hacer un viaje por cada trocito. */
    while (van < RITMO / 10) {
        AVFrame *f = m->cuadro, *u = m->formato;
        uint8_t *aqui = (uint8_t *)(b + (int64_t)van * CANALES);
        int r = siguiente(m, limite), n;
        if (r != HECHO) {
            if (!van) return r;
            break;
        }
        m->ultimo_ms = momento(m, f->best_effort_timestamp);
        if (!van) *ms = m->ultimo_ms;
        if (f->sample_rate <= 0 || f->ch_layout.nb_channels <= 0) continue;
        m->ultimo_ms += (int64_t)f->nb_samples * 1000 / f->sample_rate;
        if (f->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC) {
            int k = f->ch_layout.nb_channels;
            av_channel_layout_uninit(&f->ch_layout);
            av_channel_layout_default(&f->ch_layout, k);
        }
        if (!m->swr || u->format != f->format || u->sample_rate != f->sample_rate ||
            av_channel_layout_compare(&u->ch_layout, &f->ch_layout)) {
            AVChannelLayout dos = AV_CHANNEL_LAYOUT_STEREO;
            swr_free(&m->swr);
            if (swr_alloc_set_opts2(&m->swr, &dos, AV_SAMPLE_FMT_FLT, RITMO, &f->ch_layout, f->format,
                                    f->sample_rate, 0, NULL) < 0 ||
                swr_init(m->swr) < 0 || av_channel_layout_copy(&u->ch_layout, &f->ch_layout) < 0) {
                swr_free(&m->swr);
                return NO_VALIDO;
            }
            u->format = f->format, u->sample_rate = f->sample_rate;
        }
        n = swr_get_out_samples(m->swr, f->nb_samples);
        if (n < 0 || n > cabe) return GRANDE;
        /* Lo que no quepa en esta vuelta lo guarda el conversor para la siguiente. */
        n = swr_convert(m->swr, &aqui, cabe - van, (const uint8_t **)f->extended_data, f->nb_samples);
        av_frame_unref(f);
        if (n < 0) return NO_VALIDO;
        van += n;
    }
    *cuantos = van;
    return HECHO;
}

/* Sin índice no se puede saltar: se empieza de nuevo, y se descarta lo anterior. */
static int volver_a_empezar(Medios *m) {
    int i = m->s->index;
    enum AVCodecID codec = m->s->codecpar->codec_id;
    m->s = NULL;
    avformat_close_input(&m->f);
    if (abrir_formato(m) != HECHO || avformat_find_stream_info(m->f, NULL) < 0 ||
        i >= (int)m->f->nb_streams || m->f->streams[i]->codecpar->codec_id != codec)
        return NO_VALIDO;
    m->s = m->f->streams[i];
    solo_una(m);
    return HECHO;
}

/* Quien llama descarta el sonido anterior a `ms`; las imágenes se descartan aquí. */
PUBLICA int32_t medios_ir(Medios *m, int64_t ms) {
    int64_t t, ms_real = ms;
    if (!m->c || !m->s || ms < 0 || ms > INT64_MAX / 2000) return NO_VALIDO;
    t = ms * 1000 + (m->f->start_time != AV_NOPTS_VALUE ? m->f->start_time : 0);
    t = av_rescale_q(t, AV_TIME_BASE_Q, m->s->time_base);
    if (avformat_seek_file(m->f, m->s->index, INT64_MIN, t, t, 0) < 0 &&
        av_seek_frame(m->f, m->s->index, t, AVSEEK_FLAG_BACKWARD) < 0) {
        if (volver_a_empezar(m) != HECHO) return NO_VALIDO;
        ms_real = 0;
    }
    avcodec_flush_buffers(m->c);
    swr_free(&m->swr);
    m->agotado = 0, m->saltado = ms_real > 0;
    m->ultimo_ms = ms_real;
    m->buscar_ms = ms;
    return HECHO;
}
