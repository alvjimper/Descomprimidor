//! Sustituye a GDI32 y USER32 en PDFium. Ninguna función hace nada: así el visor de PDF
//! vive sin acceso al sistema gráfico de Windows, por donde suelen escapar los ataques.
//! PDFium dibuja por su cuenta en memoria; estas funciones solo las usa para imprimir y
//! para buscar letras, y de eso último se encarga `visor-simple/src/letras.rs`.
#![allow(non_snake_case)]

macro_rules! vacias {
    ($($nombre:ident)*) => {$(
        /// Siempre cero, que en todas estas funciones significa «no se pudo».
        // SAFETY: nadie más define estos nombres dentro de esta DLL. En 64 bits quien llama
        // retira los parámetros, así que se pueden ignorar.
        #[unsafe(no_mangle)]
        pub extern "system" fn $nombre() -> usize {
            0
        }
    )*};
}
vacias! {
    BeginPath
    BitBlt
    CloseFigure
    CreateBitmap
    CreateCompatibleBitmap
    CreateCompatibleDC
    CreateFontA
    CreateFontIndirectA
    CreatePen
    CreateRectRgn
    CreateSolidBrush
    DeleteDC
    DeleteObject
    EndPath
    EnumFontFamiliesExA
    ExtCreatePen
    ExtEscape
    FillPath
    GdiComment
    GetCharWidthW
    GetClipBox
    GetClipRgn
    GetDIBits
    GetDeviceCaps
    GetFontData
    GetObjectType
    GetObjectW
    GetOutlineTextMetricsW
    GetRegionData
    GetTextFaceA
    GetTextMetricsW
    IntersectClipRect
    LineTo
    MoveToEx
    PolyBezierTo
    RestoreDC
    SaveDC
    SelectClipPath
    SelectObject
    SetDIBitsToDevice
    SetMiterLimit
    SetPolyFillMode
    SetStretchBltMode
    StretchDIBits
    StrokeAndFillPath
    StrokePath
    WidenPath
    FillRect
    GetDC
    ReleaseDC
}
