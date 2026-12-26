//! What FFmpeg 7.1 looks like from outside. Made with bindgen from the headers of FFmpeg 7.1.2
//! (LGPL-2.1-or-later), and cut down to what `decoder` uses.

pub const LIBAVUTIL_VERSION_MAJOR: u32 = 59;
pub const AV_LOG_QUIET: i32 = -8;
pub const LIBAVCODEC_VERSION_MAJOR: u32 = 61;
pub const LIBAVFORMAT_VERSION_MAJOR: u32 = 61;
pub const AVSEEK_SIZE: u32 = 65536;
pub const AVSEEK_FORCE: u32 = 131072;
pub const AV_DISPOSITION_ATTACHED_PIC: u32 = 1024;
pub const AVSEEK_FLAG_BACKWARD: u32 = 1;
pub const AVSEEK_FLAG_BYTE: u32 = 2;
pub const LIBSWSCALE_VERSION_MAJOR: u32 = 8;
pub const SWS_BILINEAR: u32 = 2;
pub const LIBSWRESAMPLE_VERSION_MAJOR: u32 = 5;
pub const AVMEDIA_TYPE_VIDEO: AVMediaType = 0;
pub const AVMEDIA_TYPE_AUDIO: AVMediaType = 1;
pub type AVMediaType = ::core::ffi::c_int;
pub type AVPictureType = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVRational {
    pub num: ::core::ffi::c_int,
    pub den: ::core::ffi::c_int,
}
pub const AV_PIX_FMT_YUV420P: AVPixelFormat = 0;
pub const AV_PIX_FMT_YUVJ420P: AVPixelFormat = 12;
pub const AV_PIX_FMT_YUV420P10LE: AVPixelFormat = 62;
pub type AVPixelFormat = ::core::ffi::c_int;
pub const AVCOL_PRI_BT2020: AVColorPrimaries = 9;
pub type AVColorPrimaries = ::core::ffi::c_uint;
pub const AVCOL_TRC_SMPTE2084: AVColorTransferCharacteristic = 16;
pub const AVCOL_TRC_ARIB_STD_B67: AVColorTransferCharacteristic = 18;
pub type AVColorTransferCharacteristic = ::core::ffi::c_uint;
pub const AVCOL_SPC_BT709: AVColorSpace = 1;
pub const AVCOL_SPC_FCC: AVColorSpace = 4;
pub const AVCOL_SPC_BT470BG: AVColorSpace = 5;
pub const AVCOL_SPC_SMPTE170M: AVColorSpace = 6;
pub const AVCOL_SPC_BT2020_NCL: AVColorSpace = 9;
pub const AVCOL_SPC_BT2020_CL: AVColorSpace = 10;
pub type AVColorSpace = ::core::ffi::c_uint;
pub const AVCOL_RANGE_JPEG: AVColorRange = 2;
pub type AVColorRange = ::core::ffi::c_uint;
pub type AVChromaLocation = ::core::ffi::c_uint;
pub type AVChannelOrder = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVChannelLayout {
    pub order: AVChannelOrder,
    pub nb_channels: ::core::ffi::c_int,
    pub u: AVChannelLayout__bindgen_ty_1,
    pub opaque: *mut ::core::ffi::c_void,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub union AVChannelLayout__bindgen_ty_1 {
    pub mask: u64,
    pub map: *mut AVChannelCustom,
}
pub const AV_SAMPLE_FMT_FLT: AVSampleFormat = 3;
pub type AVSampleFormat = ::core::ffi::c_int;
pub type AVCodecID = ::core::ffi::c_uint;
pub type AVFieldOrder = ::core::ffi::c_uint;
pub const AVDISCARD_DEFAULT: AVDiscard = 0;
pub const AVDISCARD_NONREF: AVDiscard = 8;
pub type AVDiscard = ::core::ffi::c_int;
pub type AVAudioServiceType = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVBuffer {
    _unused: [u8; 0],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVBufferRef {
    pub buffer: *mut AVBuffer,
    pub data: *mut u8,
    pub size: usize,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVDictionary {
    _unused: [u8; 0],
}
pub const AV_PKT_DATA_DISPLAYMATRIX: AVPacketSideDataType = 5;
pub type AVPacketSideDataType = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVPacketSideData {
    pub data: *mut u8,
    pub size: usize,
    pub type_: AVPacketSideDataType,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVPacket {
    pub buf: *mut AVBufferRef,
    pub pts: i64,
    pub dts: i64,
    pub data: *mut u8,
    pub size: ::core::ffi::c_int,
    pub stream_index: ::core::ffi::c_int,
    pub flags: ::core::ffi::c_int,
    pub side_data: *mut AVPacketSideData,
    pub side_data_elems: ::core::ffi::c_int,
    pub duration: i64,
    pub pos: i64,
    pub opaque: *mut ::core::ffi::c_void,
    pub opaque_ref: *mut AVBufferRef,
    pub time_base: AVRational,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVCodecParameters {
    pub codec_type: AVMediaType,
    pub codec_id: AVCodecID,
    pub codec_tag: u32,
    pub extradata: *mut u8,
    pub extradata_size: ::core::ffi::c_int,
    pub coded_side_data: *mut AVPacketSideData,
    pub nb_coded_side_data: ::core::ffi::c_int,
    pub format: ::core::ffi::c_int,
    pub bit_rate: i64,
    pub bits_per_coded_sample: ::core::ffi::c_int,
    pub bits_per_raw_sample: ::core::ffi::c_int,
    pub profile: ::core::ffi::c_int,
    pub level: ::core::ffi::c_int,
    pub width: ::core::ffi::c_int,
    pub height: ::core::ffi::c_int,
    pub sample_aspect_ratio: AVRational,
    pub framerate: AVRational,
    pub field_order: AVFieldOrder,
    pub color_range: AVColorRange,
    pub color_primaries: AVColorPrimaries,
    pub color_trc: AVColorTransferCharacteristic,
    pub color_space: AVColorSpace,
    pub chroma_location: AVChromaLocation,
    pub video_delay: ::core::ffi::c_int,
    pub ch_layout: AVChannelLayout,
    pub sample_rate: ::core::ffi::c_int,
    pub block_align: ::core::ffi::c_int,
    pub frame_size: ::core::ffi::c_int,
    pub initial_padding: ::core::ffi::c_int,
    pub trailing_padding: ::core::ffi::c_int,
    pub seek_preroll: ::core::ffi::c_int,
}
pub type AVIODataMarkerType = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVIOContext {
    pub av_class: *const AVClass,
    pub buffer: *mut ::core::ffi::c_uchar,
    pub buffer_size: ::core::ffi::c_int,
    pub buf_ptr: *mut ::core::ffi::c_uchar,
    pub buf_end: *mut ::core::ffi::c_uchar,
    pub opaque: *mut ::core::ffi::c_void,
    pub read_packet: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            buf: *mut u8,
            buf_size: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub write_packet: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            buf: *const u8,
            buf_size: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub seek: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            offset: i64,
            whence: ::core::ffi::c_int,
        ) -> i64,
    >,
    pub pos: i64,
    pub eof_reached: ::core::ffi::c_int,
    pub error: ::core::ffi::c_int,
    pub write_flag: ::core::ffi::c_int,
    pub max_packet_size: ::core::ffi::c_int,
    pub min_packet_size: ::core::ffi::c_int,
    pub checksum: ::core::ffi::c_ulong,
    pub checksum_ptr: *mut ::core::ffi::c_uchar,
    pub update_checksum: ::core::option::Option<
        unsafe extern "C" fn(
            checksum: ::core::ffi::c_ulong,
            buf: *const u8,
            size: ::core::ffi::c_uint,
        ) -> ::core::ffi::c_ulong,
    >,
    pub read_pause: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            pause: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub read_seek: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            stream_index: ::core::ffi::c_int,
            timestamp: i64,
            flags: ::core::ffi::c_int,
        ) -> i64,
    >,
    pub seekable: ::core::ffi::c_int,
    pub direct: ::core::ffi::c_int,
    pub protocol_whitelist: *const ::core::ffi::c_char,
    pub protocol_blacklist: *const ::core::ffi::c_char,
    pub write_data_type: ::core::option::Option<
        unsafe extern "C" fn(
            opaque: *mut ::core::ffi::c_void,
            buf: *const u8,
            buf_size: ::core::ffi::c_int,
            type_: AVIODataMarkerType,
            time: i64,
        ) -> ::core::ffi::c_int,
    >,
    pub ignore_boundary_point: ::core::ffi::c_int,
    pub buf_ptr_max: *mut ::core::ffi::c_uchar,
    pub bytes_read: i64,
    pub bytes_written: i64,
}
pub type AVFrameSideDataType = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVFrameSideData {
    pub type_: AVFrameSideDataType,
    pub data: *mut u8,
    pub size: usize,
    pub metadata: *mut AVDictionary,
    pub buf: *mut AVBufferRef,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVFrame {
    pub data: [*mut u8; 8usize],
    pub linesize: [::core::ffi::c_int; 8usize],
    pub extended_data: *mut *mut u8,
    pub width: ::core::ffi::c_int,
    pub height: ::core::ffi::c_int,
    pub nb_samples: ::core::ffi::c_int,
    pub format: ::core::ffi::c_int,
    pub key_frame: ::core::ffi::c_int,
    pub pict_type: AVPictureType,
    pub sample_aspect_ratio: AVRational,
    pub pts: i64,
    pub pkt_dts: i64,
    pub time_base: AVRational,
    pub quality: ::core::ffi::c_int,
    pub opaque: *mut ::core::ffi::c_void,
    pub repeat_pict: ::core::ffi::c_int,
    pub interlaced_frame: ::core::ffi::c_int,
    pub top_field_first: ::core::ffi::c_int,
    pub palette_has_changed: ::core::ffi::c_int,
    pub sample_rate: ::core::ffi::c_int,
    pub buf: [*mut AVBufferRef; 8usize],
    pub extended_buf: *mut *mut AVBufferRef,
    pub nb_extended_buf: ::core::ffi::c_int,
    pub side_data: *mut *mut AVFrameSideData,
    pub nb_side_data: ::core::ffi::c_int,
    pub flags: ::core::ffi::c_int,
    pub color_range: AVColorRange,
    pub color_primaries: AVColorPrimaries,
    pub color_trc: AVColorTransferCharacteristic,
    pub colorspace: AVColorSpace,
    pub chroma_location: AVChromaLocation,
    pub best_effort_timestamp: i64,
    pub pkt_pos: i64,
    pub metadata: *mut AVDictionary,
    pub decode_error_flags: ::core::ffi::c_int,
    pub pkt_size: ::core::ffi::c_int,
    pub hw_frames_ctx: *mut AVBufferRef,
    pub opaque_ref: *mut AVBufferRef,
    pub crop_top: usize,
    pub crop_bottom: usize,
    pub crop_left: usize,
    pub crop_right: usize,
    pub private_ref: *mut AVBufferRef,
    pub ch_layout: AVChannelLayout,
    pub duration: i64,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVCodec {
    pub name: *const ::core::ffi::c_char,
    pub long_name: *const ::core::ffi::c_char,
    pub type_: AVMediaType,
    pub id: AVCodecID,
    pub capabilities: ::core::ffi::c_int,
    pub max_lowres: u8,
    pub supported_framerates: *const AVRational,
    pub pix_fmts: *const AVPixelFormat,
    pub supported_samplerates: *const ::core::ffi::c_int,
    pub sample_fmts: *const AVSampleFormat,
    pub priv_class: *const AVClass,
    pub profiles: *const AVProfile,
    pub wrapper_name: *const ::core::ffi::c_char,
    pub ch_layouts: *const AVChannelLayout,
}
#[repr(C)]
#[repr(align(8))]
#[derive(Copy, Clone)]
pub struct AVOutputFormat {
    pub _bindgen_opaque_blob: [u64; 8usize],
}
#[repr(C)]
#[repr(align(8))]
#[derive(Copy, Clone)]
pub struct AVInputFormat {
    pub _bindgen_opaque_blob: [u64; 7usize],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVStream {
    pub av_class: *const AVClass,
    pub index: ::core::ffi::c_int,
    pub id: ::core::ffi::c_int,
    pub codecpar: *mut AVCodecParameters,
    pub priv_data: *mut ::core::ffi::c_void,
    pub time_base: AVRational,
    pub start_time: i64,
    pub duration: i64,
    pub nb_frames: i64,
    pub disposition: ::core::ffi::c_int,
    pub discard: AVDiscard,
    pub sample_aspect_ratio: AVRational,
    pub metadata: *mut AVDictionary,
    pub avg_frame_rate: AVRational,
    pub attached_pic: AVPacket,
    pub side_data: *mut AVPacketSideData,
    pub nb_side_data: ::core::ffi::c_int,
    pub event_flags: ::core::ffi::c_int,
    pub r_frame_rate: AVRational,
    pub pts_wrap_bits: ::core::ffi::c_int,
}
pub type av_format_control_message = ::core::option::Option<
    unsafe extern "C" fn(
        s: *mut AVFormatContext,
        type_: ::core::ffi::c_int,
        data: *mut ::core::ffi::c_void,
        data_size: usize,
    ) -> ::core::ffi::c_int,
>;
pub type AVDurationEstimationMethod = ::core::ffi::c_uint;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVFormatContext {
    pub av_class: *const AVClass,
    pub iformat: *const AVInputFormat,
    pub oformat: *const AVOutputFormat,
    pub priv_data: *mut ::core::ffi::c_void,
    pub pb: *mut AVIOContext,
    pub ctx_flags: ::core::ffi::c_int,
    pub nb_streams: ::core::ffi::c_uint,
    pub streams: *mut *mut AVStream,
    pub nb_stream_groups: ::core::ffi::c_uint,
    pub stream_groups: *mut *mut AVStreamGroup,
    pub nb_chapters: ::core::ffi::c_uint,
    pub chapters: *mut *mut AVChapter,
    pub url: *mut ::core::ffi::c_char,
    pub start_time: i64,
    pub duration: i64,
    pub bit_rate: i64,
    pub packet_size: ::core::ffi::c_uint,
    pub max_delay: ::core::ffi::c_int,
    pub flags: ::core::ffi::c_int,
    pub probesize: i64,
    pub max_analyze_duration: i64,
    pub key: *const u8,
    pub keylen: ::core::ffi::c_int,
    pub nb_programs: ::core::ffi::c_uint,
    pub programs: *mut *mut AVProgram,
    pub video_codec_id: AVCodecID,
    pub audio_codec_id: AVCodecID,
    pub subtitle_codec_id: AVCodecID,
    pub data_codec_id: AVCodecID,
    pub metadata: *mut AVDictionary,
    pub start_time_realtime: i64,
    pub fps_probe_size: ::core::ffi::c_int,
    pub error_recognition: ::core::ffi::c_int,
    pub interrupt_callback: AVIOInterruptCB,
    pub debug: ::core::ffi::c_int,
    pub max_streams: ::core::ffi::c_int,
    pub max_index_size: ::core::ffi::c_uint,
    pub max_picture_buffer: ::core::ffi::c_uint,
    pub max_interleave_delta: i64,
    pub max_ts_probe: ::core::ffi::c_int,
    pub max_chunk_duration: ::core::ffi::c_int,
    pub max_chunk_size: ::core::ffi::c_int,
    pub max_probe_packets: ::core::ffi::c_int,
    pub strict_std_compliance: ::core::ffi::c_int,
    pub event_flags: ::core::ffi::c_int,
    pub avoid_negative_ts: ::core::ffi::c_int,
    pub audio_preload: ::core::ffi::c_int,
    pub use_wallclock_as_timestamps: ::core::ffi::c_int,
    pub skip_estimate_duration_from_pts: ::core::ffi::c_int,
    pub avio_flags: ::core::ffi::c_int,
    pub duration_estimation_method: AVDurationEstimationMethod,
    pub skip_initial_bytes: i64,
    pub correct_ts_overflow: ::core::ffi::c_uint,
    pub seek2any: ::core::ffi::c_int,
    pub flush_packets: ::core::ffi::c_int,
    pub probe_score: ::core::ffi::c_int,
    pub format_probesize: ::core::ffi::c_int,
    pub codec_whitelist: *mut ::core::ffi::c_char,
    pub format_whitelist: *mut ::core::ffi::c_char,
    pub protocol_whitelist: *mut ::core::ffi::c_char,
    pub protocol_blacklist: *mut ::core::ffi::c_char,
    pub io_repositioned: ::core::ffi::c_int,
    pub video_codec: *const AVCodec,
    pub audio_codec: *const AVCodec,
    pub subtitle_codec: *const AVCodec,
    pub data_codec: *const AVCodec,
    pub metadata_header_padding: ::core::ffi::c_int,
    pub opaque: *mut ::core::ffi::c_void,
    pub control_message_cb: av_format_control_message,
    pub output_ts_offset: i64,
    pub dump_separator: *mut u8,
    pub io_open: ::core::option::Option<
        unsafe extern "C" fn(
            s: *mut AVFormatContext,
            pb: *mut *mut AVIOContext,
            url: *const ::core::ffi::c_char,
            flags: ::core::ffi::c_int,
            options: *mut *mut AVDictionary,
        ) -> ::core::ffi::c_int,
    >,
    pub io_close2: ::core::option::Option<
        unsafe extern "C" fn(s: *mut AVFormatContext, pb: *mut AVIOContext) -> ::core::ffi::c_int,
    >,
    pub duration_probesize: i64,
}
#[repr(C)]
#[repr(align(8))]
#[derive(Copy, Clone)]
pub struct AVCodecDescriptor {
    pub _bindgen_opaque_blob: [u64; 6usize],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVCodecContext {
    pub av_class: *const AVClass,
    pub log_level_offset: ::core::ffi::c_int,
    pub codec_type: AVMediaType,
    pub codec: *const AVCodec,
    pub codec_id: AVCodecID,
    pub codec_tag: ::core::ffi::c_uint,
    pub priv_data: *mut ::core::ffi::c_void,
    pub internal: *mut AVCodecInternal,
    pub opaque: *mut ::core::ffi::c_void,
    pub bit_rate: i64,
    pub flags: ::core::ffi::c_int,
    pub flags2: ::core::ffi::c_int,
    pub extradata: *mut u8,
    pub extradata_size: ::core::ffi::c_int,
    pub time_base: AVRational,
    pub pkt_timebase: AVRational,
    pub framerate: AVRational,
    pub ticks_per_frame: ::core::ffi::c_int,
    pub delay: ::core::ffi::c_int,
    pub width: ::core::ffi::c_int,
    pub height: ::core::ffi::c_int,
    pub coded_width: ::core::ffi::c_int,
    pub coded_height: ::core::ffi::c_int,
    pub sample_aspect_ratio: AVRational,
    pub pix_fmt: AVPixelFormat,
    pub sw_pix_fmt: AVPixelFormat,
    pub color_primaries: AVColorPrimaries,
    pub color_trc: AVColorTransferCharacteristic,
    pub colorspace: AVColorSpace,
    pub color_range: AVColorRange,
    pub chroma_sample_location: AVChromaLocation,
    pub field_order: AVFieldOrder,
    pub refs: ::core::ffi::c_int,
    pub has_b_frames: ::core::ffi::c_int,
    pub slice_flags: ::core::ffi::c_int,
    pub draw_horiz_band: ::core::option::Option<
        unsafe extern "C" fn(
            s: *mut AVCodecContext,
            src: *const AVFrame,
            offset: *mut ::core::ffi::c_int,
            y: ::core::ffi::c_int,
            type_: ::core::ffi::c_int,
            height: ::core::ffi::c_int,
        ),
    >,
    pub get_format: ::core::option::Option<
        unsafe extern "C" fn(s: *mut AVCodecContext, fmt: *const AVPixelFormat) -> AVPixelFormat,
    >,
    pub max_b_frames: ::core::ffi::c_int,
    pub b_quant_factor: f32,
    pub b_quant_offset: f32,
    pub i_quant_factor: f32,
    pub i_quant_offset: f32,
    pub lumi_masking: f32,
    pub temporal_cplx_masking: f32,
    pub spatial_cplx_masking: f32,
    pub p_masking: f32,
    pub dark_masking: f32,
    pub nsse_weight: ::core::ffi::c_int,
    pub me_cmp: ::core::ffi::c_int,
    pub me_sub_cmp: ::core::ffi::c_int,
    pub mb_cmp: ::core::ffi::c_int,
    pub ildct_cmp: ::core::ffi::c_int,
    pub dia_size: ::core::ffi::c_int,
    pub last_predictor_count: ::core::ffi::c_int,
    pub me_pre_cmp: ::core::ffi::c_int,
    pub pre_dia_size: ::core::ffi::c_int,
    pub me_subpel_quality: ::core::ffi::c_int,
    pub me_range: ::core::ffi::c_int,
    pub mb_decision: ::core::ffi::c_int,
    pub intra_matrix: *mut u16,
    pub inter_matrix: *mut u16,
    pub chroma_intra_matrix: *mut u16,
    pub intra_dc_precision: ::core::ffi::c_int,
    pub mb_lmin: ::core::ffi::c_int,
    pub mb_lmax: ::core::ffi::c_int,
    pub bidir_refine: ::core::ffi::c_int,
    pub keyint_min: ::core::ffi::c_int,
    pub gop_size: ::core::ffi::c_int,
    pub mv0_threshold: ::core::ffi::c_int,
    pub slices: ::core::ffi::c_int,
    pub sample_rate: ::core::ffi::c_int,
    pub sample_fmt: AVSampleFormat,
    pub ch_layout: AVChannelLayout,
    pub frame_size: ::core::ffi::c_int,
    pub block_align: ::core::ffi::c_int,
    pub cutoff: ::core::ffi::c_int,
    pub audio_service_type: AVAudioServiceType,
    pub request_sample_fmt: AVSampleFormat,
    pub initial_padding: ::core::ffi::c_int,
    pub trailing_padding: ::core::ffi::c_int,
    pub seek_preroll: ::core::ffi::c_int,
    pub get_buffer2: ::core::option::Option<
        unsafe extern "C" fn(
            s: *mut AVCodecContext,
            frame: *mut AVFrame,
            flags: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub bit_rate_tolerance: ::core::ffi::c_int,
    pub global_quality: ::core::ffi::c_int,
    pub compression_level: ::core::ffi::c_int,
    pub qcompress: f32,
    pub qblur: f32,
    pub qmin: ::core::ffi::c_int,
    pub qmax: ::core::ffi::c_int,
    pub max_qdiff: ::core::ffi::c_int,
    pub rc_buffer_size: ::core::ffi::c_int,
    pub rc_override_count: ::core::ffi::c_int,
    pub rc_override: *mut RcOverride,
    pub rc_max_rate: i64,
    pub rc_min_rate: i64,
    pub rc_max_available_vbv_use: f32,
    pub rc_min_vbv_overflow_use: f32,
    pub rc_initial_buffer_occupancy: ::core::ffi::c_int,
    pub trellis: ::core::ffi::c_int,
    pub stats_out: *mut ::core::ffi::c_char,
    pub stats_in: *mut ::core::ffi::c_char,
    pub workaround_bugs: ::core::ffi::c_int,
    pub strict_std_compliance: ::core::ffi::c_int,
    pub error_concealment: ::core::ffi::c_int,
    pub debug: ::core::ffi::c_int,
    pub err_recognition: ::core::ffi::c_int,
    pub hwaccel: *const AVHWAccel,
    pub hwaccel_context: *mut ::core::ffi::c_void,
    pub hw_frames_ctx: *mut AVBufferRef,
    pub hw_device_ctx: *mut AVBufferRef,
    pub hwaccel_flags: ::core::ffi::c_int,
    pub extra_hw_frames: ::core::ffi::c_int,
    pub error: [u64; 8usize],
    pub dct_algo: ::core::ffi::c_int,
    pub idct_algo: ::core::ffi::c_int,
    pub bits_per_coded_sample: ::core::ffi::c_int,
    pub bits_per_raw_sample: ::core::ffi::c_int,
    pub thread_count: ::core::ffi::c_int,
    pub thread_type: ::core::ffi::c_int,
    pub active_thread_type: ::core::ffi::c_int,
    pub execute: ::core::option::Option<
        unsafe extern "C" fn(
            c: *mut AVCodecContext,
            func: ::core::option::Option<
                unsafe extern "C" fn(
                    c2: *mut AVCodecContext,
                    arg: *mut ::core::ffi::c_void,
                ) -> ::core::ffi::c_int,
            >,
            arg2: *mut ::core::ffi::c_void,
            ret: *mut ::core::ffi::c_int,
            count: ::core::ffi::c_int,
            size: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub execute2: ::core::option::Option<
        unsafe extern "C" fn(
            c: *mut AVCodecContext,
            func: ::core::option::Option<
                unsafe extern "C" fn(
                    c2: *mut AVCodecContext,
                    arg: *mut ::core::ffi::c_void,
                    jobnr: ::core::ffi::c_int,
                    threadnr: ::core::ffi::c_int,
                ) -> ::core::ffi::c_int,
            >,
            arg2: *mut ::core::ffi::c_void,
            ret: *mut ::core::ffi::c_int,
            count: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub profile: ::core::ffi::c_int,
    pub level: ::core::ffi::c_int,
    pub properties: ::core::ffi::c_uint,
    pub skip_loop_filter: AVDiscard,
    pub skip_idct: AVDiscard,
    pub skip_frame: AVDiscard,
    pub skip_alpha: ::core::ffi::c_int,
    pub skip_top: ::core::ffi::c_int,
    pub skip_bottom: ::core::ffi::c_int,
    pub lowres: ::core::ffi::c_int,
    pub codec_descriptor: *const AVCodecDescriptor,
    pub sub_charenc: *mut ::core::ffi::c_char,
    pub sub_charenc_mode: ::core::ffi::c_int,
    pub subtitle_header_size: ::core::ffi::c_int,
    pub subtitle_header: *mut u8,
    pub dump_separator: *mut u8,
    pub codec_whitelist: *mut ::core::ffi::c_char,
    pub coded_side_data: *mut AVPacketSideData,
    pub nb_coded_side_data: ::core::ffi::c_int,
    pub export_side_data: ::core::ffi::c_int,
    pub max_pixels: i64,
    pub apply_cropping: ::core::ffi::c_int,
    pub discard_damaged_percentage: ::core::ffi::c_int,
    pub max_samples: i64,
    pub get_encode_buffer: ::core::option::Option<
        unsafe extern "C" fn(
            s: *mut AVCodecContext,
            pkt: *mut AVPacket,
            flags: ::core::ffi::c_int,
        ) -> ::core::ffi::c_int,
    >,
    pub frame_num: i64,
    pub side_data_prefer_packet: *mut ::core::ffi::c_int,
    pub nb_side_data_prefer_packet: ::core::ffi::c_uint,
    pub decoded_side_data: *mut *mut AVFrameSideData,
    pub nb_decoded_side_data: ::core::ffi::c_int,
}
#[repr(C)]
#[repr(align(8))]
#[derive(Copy, Clone)]
pub struct AVHWAccel {
    pub _bindgen_opaque_blob: [u64; 3usize],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct SwsContext {
    _unused: [u8; 0],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct SwrContext {
    _unused: [u8; 0],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVComponentDescriptor {
    pub plane: ::core::ffi::c_int,
    pub step: ::core::ffi::c_int,
    pub offset: ::core::ffi::c_int,
    pub shift: ::core::ffi::c_int,
    pub depth: ::core::ffi::c_int,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVPixFmtDescriptor {
    pub name: *const ::core::ffi::c_char,
    pub nb_components: u8,
    pub log2_chroma_w: u8,
    pub log2_chroma_h: u8,
    pub flags: u64,
    pub comp: [AVComponentDescriptor; 4usize],
    pub alias: *const ::core::ffi::c_char,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVCodecInternal {
    pub _address: u8,
}
pub struct Ff {
    __library: ::libloading::Library,
    pub avutil_version: unsafe extern "C" fn() -> ::core::ffi::c_uint,
    pub av_strerror: unsafe extern "C" fn(
        errnum: ::core::ffi::c_int,
        errbuf: *mut ::core::ffi::c_char,
        errbuf_size: usize,
    ) -> ::core::ffi::c_int,
    pub av_malloc: unsafe extern "C" fn(size: usize) -> *mut ::core::ffi::c_void,
    pub av_log_set_level: unsafe extern "C" fn(level: ::core::ffi::c_int),
    pub av_channel_layout_default:
        unsafe extern "C" fn(ch_layout: *mut AVChannelLayout, nb_channels: ::core::ffi::c_int),
    pub av_packet_side_data_get: unsafe extern "C" fn(
        sd: *const AVPacketSideData,
        nb_sd: ::core::ffi::c_int,
        type_: AVPacketSideDataType,
    ) -> *const AVPacketSideData,
    pub av_packet_alloc: unsafe extern "C" fn() -> *mut AVPacket,
    pub av_packet_free: unsafe extern "C" fn(pkt: *mut *mut AVPacket),
    pub av_packet_unref: unsafe extern "C" fn(pkt: *mut AVPacket),
    pub av_packet_move_ref: unsafe extern "C" fn(dst: *mut AVPacket, src: *mut AVPacket),
    pub avio_alloc_context: unsafe extern "C" fn(
        buffer: *mut ::core::ffi::c_uchar,
        buffer_size: ::core::ffi::c_int,
        write_flag: ::core::ffi::c_int,
        opaque: *mut ::core::ffi::c_void,
        read_packet: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                buf: *mut u8,
                buf_size: ::core::ffi::c_int,
            ) -> ::core::ffi::c_int,
        >,
        write_packet: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                buf: *const u8,
                buf_size: ::core::ffi::c_int,
            ) -> ::core::ffi::c_int,
        >,
        seek: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                offset: i64,
                whence: ::core::ffi::c_int,
            ) -> i64,
        >,
    ) -> *mut AVIOContext,
    pub av_frame_alloc: unsafe extern "C" fn() -> *mut AVFrame,
    pub av_frame_free: unsafe extern "C" fn(frame: *mut *mut AVFrame),
    pub av_frame_unref: unsafe extern "C" fn(frame: *mut AVFrame),
    pub avcodec_find_decoder: unsafe extern "C" fn(id: AVCodecID) -> *const AVCodec,
    pub avformat_version: unsafe extern "C" fn() -> ::core::ffi::c_uint,
    pub avformat_alloc_context: unsafe extern "C" fn() -> *mut AVFormatContext,
    pub avformat_open_input: unsafe extern "C" fn(
        ps: *mut *mut AVFormatContext,
        url: *const ::core::ffi::c_char,
        fmt: *const AVInputFormat,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int,
    pub avformat_find_stream_info: unsafe extern "C" fn(
        ic: *mut AVFormatContext,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int,
    pub av_find_best_stream: unsafe extern "C" fn(
        ic: *mut AVFormatContext,
        type_: AVMediaType,
        wanted_stream_nb: ::core::ffi::c_int,
        related_stream: ::core::ffi::c_int,
        decoder_ret: *mut *const AVCodec,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int,
    pub av_read_frame:
        unsafe extern "C" fn(s: *mut AVFormatContext, pkt: *mut AVPacket) -> ::core::ffi::c_int,
    pub av_seek_frame: unsafe extern "C" fn(
        s: *mut AVFormatContext,
        stream_index: ::core::ffi::c_int,
        timestamp: i64,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int,
    pub avformat_seek_file: unsafe extern "C" fn(
        s: *mut AVFormatContext,
        stream_index: ::core::ffi::c_int,
        min_ts: i64,
        ts: i64,
        max_ts: i64,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int,
    pub avformat_close_input: unsafe extern "C" fn(s: *mut *mut AVFormatContext),
    pub av_guess_sample_aspect_ratio: unsafe extern "C" fn(
        format: *mut AVFormatContext,
        stream: *mut AVStream,
        frame: *mut AVFrame,
    ) -> AVRational,
    pub av_guess_frame_rate: unsafe extern "C" fn(
        ctx: *mut AVFormatContext,
        stream: *mut AVStream,
        frame: *mut AVFrame,
    ) -> AVRational,
    pub avcodec_version: unsafe extern "C" fn() -> ::core::ffi::c_uint,
    pub avcodec_alloc_context3: unsafe extern "C" fn(codec: *const AVCodec) -> *mut AVCodecContext,
    pub avcodec_free_context: unsafe extern "C" fn(avctx: *mut *mut AVCodecContext),
    pub avcodec_parameters_to_context: unsafe extern "C" fn(
        codec: *mut AVCodecContext,
        par: *const AVCodecParameters,
    ) -> ::core::ffi::c_int,
    pub avcodec_open2: unsafe extern "C" fn(
        avctx: *mut AVCodecContext,
        codec: *const AVCodec,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int,
    pub avcodec_send_packet: unsafe extern "C" fn(
        avctx: *mut AVCodecContext,
        avpkt: *const AVPacket,
    ) -> ::core::ffi::c_int,
    pub avcodec_receive_frame:
        unsafe extern "C" fn(avctx: *mut AVCodecContext, frame: *mut AVFrame) -> ::core::ffi::c_int,
    pub avcodec_flush_buffers: unsafe extern "C" fn(avctx: *mut AVCodecContext),
    pub swscale_version: unsafe extern "C" fn() -> ::core::ffi::c_uint,
    pub sws_freeContext: unsafe extern "C" fn(swsContext: *mut SwsContext),
    pub sws_scale: unsafe extern "C" fn(
        c: *mut SwsContext,
        srcSlice: *const *const u8,
        srcStride: *const ::core::ffi::c_int,
        srcSliceY: ::core::ffi::c_int,
        srcSliceH: ::core::ffi::c_int,
        dst: *const *mut u8,
        dstStride: *const ::core::ffi::c_int,
    ) -> ::core::ffi::c_int,
    pub sws_getCachedContext: unsafe extern "C" fn(
        context: *mut SwsContext,
        srcW: ::core::ffi::c_int,
        srcH: ::core::ffi::c_int,
        srcFormat: AVPixelFormat,
        dstW: ::core::ffi::c_int,
        dstH: ::core::ffi::c_int,
        dstFormat: AVPixelFormat,
        flags: ::core::ffi::c_int,
        srcFilter: *mut SwsFilter,
        dstFilter: *mut SwsFilter,
        param: *const f64,
    ) -> *mut SwsContext,
    pub swr_init: unsafe extern "C" fn(s: *mut SwrContext) -> ::core::ffi::c_int,
    pub swr_alloc_set_opts2: unsafe extern "C" fn(
        ps: *mut *mut SwrContext,
        out_ch_layout: *const AVChannelLayout,
        out_sample_fmt: AVSampleFormat,
        out_sample_rate: ::core::ffi::c_int,
        in_ch_layout: *const AVChannelLayout,
        in_sample_fmt: AVSampleFormat,
        in_sample_rate: ::core::ffi::c_int,
        log_offset: ::core::ffi::c_int,
        log_ctx: *mut ::core::ffi::c_void,
    ) -> ::core::ffi::c_int,
    pub swr_free: unsafe extern "C" fn(s: *mut *mut SwrContext),
    pub swr_convert: unsafe extern "C" fn(
        s: *mut SwrContext,
        out: *const *mut u8,
        out_count: ::core::ffi::c_int,
        in_: *const *const u8,
        in_count: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int,
    pub swresample_version: unsafe extern "C" fn() -> ::core::ffi::c_uint,
    pub av_display_rotation_get: unsafe extern "C" fn(matrix: *const i32) -> f64,
    pub av_pix_fmt_desc_get:
        unsafe extern "C" fn(pix_fmt: AVPixelFormat) -> *const AVPixFmtDescriptor,
}
impl Ff {
    pub unsafe fn new<P>(path: P) -> Result<Self, ::libloading::Error>
    where
        P: AsRef<::std::ffi::OsStr>,
    {
        let library = ::libloading::Library::new(path)?;
        Self::from_library(library)
    }
    pub unsafe fn from_library<L>(library: L) -> Result<Self, ::libloading::Error>
    where
        L: Into<::libloading::Library>,
    {
        let __library = library.into();
        let avutil_version = __library.get(b"avutil_version\0").map(|sym| *sym)?;
        let av_strerror = __library.get(b"av_strerror\0").map(|sym| *sym)?;
        let av_malloc = __library.get(b"av_malloc\0").map(|sym| *sym)?;
        let av_log_set_level = __library.get(b"av_log_set_level\0").map(|sym| *sym)?;
        let av_channel_layout_default = __library
            .get(b"av_channel_layout_default\0")
            .map(|sym| *sym)?;
        let av_packet_side_data_get = __library
            .get(b"av_packet_side_data_get\0")
            .map(|sym| *sym)?;
        let av_packet_alloc = __library.get(b"av_packet_alloc\0").map(|sym| *sym)?;
        let av_packet_free = __library.get(b"av_packet_free\0").map(|sym| *sym)?;
        let av_packet_unref = __library.get(b"av_packet_unref\0").map(|sym| *sym)?;
        let av_packet_move_ref = __library.get(b"av_packet_move_ref\0").map(|sym| *sym)?;
        let avio_alloc_context = __library.get(b"avio_alloc_context\0").map(|sym| *sym)?;
        let av_frame_alloc = __library.get(b"av_frame_alloc\0").map(|sym| *sym)?;
        let av_frame_free = __library.get(b"av_frame_free\0").map(|sym| *sym)?;
        let av_frame_unref = __library.get(b"av_frame_unref\0").map(|sym| *sym)?;
        let avcodec_find_decoder = __library.get(b"avcodec_find_decoder\0").map(|sym| *sym)?;
        let avformat_version = __library.get(b"avformat_version\0").map(|sym| *sym)?;
        let avformat_alloc_context = __library.get(b"avformat_alloc_context\0").map(|sym| *sym)?;
        let avformat_open_input = __library.get(b"avformat_open_input\0").map(|sym| *sym)?;
        let avformat_find_stream_info = __library
            .get(b"avformat_find_stream_info\0")
            .map(|sym| *sym)?;
        let av_find_best_stream = __library.get(b"av_find_best_stream\0").map(|sym| *sym)?;
        let av_read_frame = __library.get(b"av_read_frame\0").map(|sym| *sym)?;
        let av_seek_frame = __library.get(b"av_seek_frame\0").map(|sym| *sym)?;
        let avformat_seek_file = __library.get(b"avformat_seek_file\0").map(|sym| *sym)?;
        let avformat_close_input = __library.get(b"avformat_close_input\0").map(|sym| *sym)?;
        let av_guess_sample_aspect_ratio = __library
            .get(b"av_guess_sample_aspect_ratio\0")
            .map(|sym| *sym)?;
        let av_guess_frame_rate = __library.get(b"av_guess_frame_rate\0").map(|sym| *sym)?;
        let avcodec_version = __library.get(b"avcodec_version\0").map(|sym| *sym)?;
        let avcodec_alloc_context3 = __library.get(b"avcodec_alloc_context3\0").map(|sym| *sym)?;
        let avcodec_free_context = __library.get(b"avcodec_free_context\0").map(|sym| *sym)?;
        let avcodec_parameters_to_context = __library
            .get(b"avcodec_parameters_to_context\0")
            .map(|sym| *sym)?;
        let avcodec_open2 = __library.get(b"avcodec_open2\0").map(|sym| *sym)?;
        let avcodec_send_packet = __library.get(b"avcodec_send_packet\0").map(|sym| *sym)?;
        let avcodec_receive_frame = __library.get(b"avcodec_receive_frame\0").map(|sym| *sym)?;
        let avcodec_flush_buffers = __library.get(b"avcodec_flush_buffers\0").map(|sym| *sym)?;
        let swscale_version = __library.get(b"swscale_version\0").map(|sym| *sym)?;
        let sws_freeContext = __library.get(b"sws_freeContext\0").map(|sym| *sym)?;
        let sws_scale = __library.get(b"sws_scale\0").map(|sym| *sym)?;
        let sws_getCachedContext = __library.get(b"sws_getCachedContext\0").map(|sym| *sym)?;
        let swr_init = __library.get(b"swr_init\0").map(|sym| *sym)?;
        let swr_alloc_set_opts2 = __library.get(b"swr_alloc_set_opts2\0").map(|sym| *sym)?;
        let swr_free = __library.get(b"swr_free\0").map(|sym| *sym)?;
        let swr_convert = __library.get(b"swr_convert\0").map(|sym| *sym)?;
        let swresample_version = __library.get(b"swresample_version\0").map(|sym| *sym)?;
        let av_display_rotation_get = __library
            .get(b"av_display_rotation_get\0")
            .map(|sym| *sym)?;
        let av_pix_fmt_desc_get = __library.get(b"av_pix_fmt_desc_get\0").map(|sym| *sym)?;
        Ok(Ff {
            __library,
            avutil_version,
            av_strerror,
            av_malloc,
            av_log_set_level,
            av_channel_layout_default,
            av_packet_side_data_get,
            av_packet_alloc,
            av_packet_free,
            av_packet_unref,
            av_packet_move_ref,
            avio_alloc_context,
            av_frame_alloc,
            av_frame_free,
            av_frame_unref,
            avcodec_find_decoder,
            avformat_version,
            avformat_alloc_context,
            avformat_open_input,
            avformat_find_stream_info,
            av_find_best_stream,
            av_read_frame,
            av_seek_frame,
            avformat_seek_file,
            avformat_close_input,
            av_guess_sample_aspect_ratio,
            av_guess_frame_rate,
            avcodec_version,
            avcodec_alloc_context3,
            avcodec_free_context,
            avcodec_parameters_to_context,
            avcodec_open2,
            avcodec_send_packet,
            avcodec_receive_frame,
            avcodec_flush_buffers,
            swscale_version,
            sws_freeContext,
            sws_scale,
            sws_getCachedContext,
            swr_init,
            swr_alloc_set_opts2,
            swr_free,
            swr_convert,
            swresample_version,
            av_display_rotation_get,
            av_pix_fmt_desc_get,
        })
    }
    pub unsafe fn avutil_version(&self) -> ::core::ffi::c_uint {
        (self.avutil_version)()
    }
    pub unsafe fn av_strerror(
        &self,
        errnum: ::core::ffi::c_int,
        errbuf: *mut ::core::ffi::c_char,
        errbuf_size: usize,
    ) -> ::core::ffi::c_int {
        (self.av_strerror)(errnum, errbuf, errbuf_size)
    }
    pub unsafe fn av_malloc(&self, size: usize) -> *mut ::core::ffi::c_void {
        (self.av_malloc)(size)
    }
    pub unsafe fn av_log_set_level(&self, level: ::core::ffi::c_int) {
        (self.av_log_set_level)(level)
    }
    pub unsafe fn av_channel_layout_default(
        &self,
        ch_layout: *mut AVChannelLayout,
        nb_channels: ::core::ffi::c_int,
    ) {
        (self.av_channel_layout_default)(ch_layout, nb_channels)
    }
    pub unsafe fn av_packet_side_data_get(
        &self,
        sd: *const AVPacketSideData,
        nb_sd: ::core::ffi::c_int,
        type_: AVPacketSideDataType,
    ) -> *const AVPacketSideData {
        (self.av_packet_side_data_get)(sd, nb_sd, type_)
    }
    pub unsafe fn av_packet_alloc(&self) -> *mut AVPacket {
        (self.av_packet_alloc)()
    }
    pub unsafe fn av_packet_free(&self, pkt: *mut *mut AVPacket) {
        (self.av_packet_free)(pkt)
    }
    pub unsafe fn av_packet_unref(&self, pkt: *mut AVPacket) {
        (self.av_packet_unref)(pkt)
    }
    pub unsafe fn av_packet_move_ref(&self, dst: *mut AVPacket, src: *mut AVPacket) {
        (self.av_packet_move_ref)(dst, src)
    }
    pub unsafe fn avio_alloc_context(
        &self,
        buffer: *mut ::core::ffi::c_uchar,
        buffer_size: ::core::ffi::c_int,
        write_flag: ::core::ffi::c_int,
        opaque: *mut ::core::ffi::c_void,
        read_packet: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                buf: *mut u8,
                buf_size: ::core::ffi::c_int,
            ) -> ::core::ffi::c_int,
        >,
        write_packet: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                buf: *const u8,
                buf_size: ::core::ffi::c_int,
            ) -> ::core::ffi::c_int,
        >,
        seek: ::core::option::Option<
            unsafe extern "C" fn(
                opaque: *mut ::core::ffi::c_void,
                offset: i64,
                whence: ::core::ffi::c_int,
            ) -> i64,
        >,
    ) -> *mut AVIOContext {
        (self.avio_alloc_context)(
            buffer,
            buffer_size,
            write_flag,
            opaque,
            read_packet,
            write_packet,
            seek,
        )
    }
    pub unsafe fn av_frame_alloc(&self) -> *mut AVFrame {
        (self.av_frame_alloc)()
    }
    pub unsafe fn av_frame_free(&self, frame: *mut *mut AVFrame) {
        (self.av_frame_free)(frame)
    }
    pub unsafe fn av_frame_unref(&self, frame: *mut AVFrame) {
        (self.av_frame_unref)(frame)
    }
    pub unsafe fn avcodec_find_decoder(&self, id: AVCodecID) -> *const AVCodec {
        (self.avcodec_find_decoder)(id)
    }
    pub unsafe fn avformat_version(&self) -> ::core::ffi::c_uint {
        (self.avformat_version)()
    }
    pub unsafe fn avformat_alloc_context(&self) -> *mut AVFormatContext {
        (self.avformat_alloc_context)()
    }
    pub unsafe fn avformat_open_input(
        &self,
        ps: *mut *mut AVFormatContext,
        url: *const ::core::ffi::c_char,
        fmt: *const AVInputFormat,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int {
        (self.avformat_open_input)(ps, url, fmt, options)
    }
    pub unsafe fn avformat_find_stream_info(
        &self,
        ic: *mut AVFormatContext,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int {
        (self.avformat_find_stream_info)(ic, options)
    }
    pub unsafe fn av_find_best_stream(
        &self,
        ic: *mut AVFormatContext,
        type_: AVMediaType,
        wanted_stream_nb: ::core::ffi::c_int,
        related_stream: ::core::ffi::c_int,
        decoder_ret: *mut *const AVCodec,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int {
        (self.av_find_best_stream)(
            ic,
            type_,
            wanted_stream_nb,
            related_stream,
            decoder_ret,
            flags,
        )
    }
    pub unsafe fn av_read_frame(
        &self,
        s: *mut AVFormatContext,
        pkt: *mut AVPacket,
    ) -> ::core::ffi::c_int {
        (self.av_read_frame)(s, pkt)
    }
    pub unsafe fn av_seek_frame(
        &self,
        s: *mut AVFormatContext,
        stream_index: ::core::ffi::c_int,
        timestamp: i64,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int {
        (self.av_seek_frame)(s, stream_index, timestamp, flags)
    }
    pub unsafe fn avformat_seek_file(
        &self,
        s: *mut AVFormatContext,
        stream_index: ::core::ffi::c_int,
        min_ts: i64,
        ts: i64,
        max_ts: i64,
        flags: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int {
        (self.avformat_seek_file)(s, stream_index, min_ts, ts, max_ts, flags)
    }
    pub unsafe fn avformat_close_input(&self, s: *mut *mut AVFormatContext) {
        (self.avformat_close_input)(s)
    }
    pub unsafe fn av_guess_sample_aspect_ratio(
        &self,
        format: *mut AVFormatContext,
        stream: *mut AVStream,
        frame: *mut AVFrame,
    ) -> AVRational {
        (self.av_guess_sample_aspect_ratio)(format, stream, frame)
    }
    pub unsafe fn av_guess_frame_rate(
        &self,
        ctx: *mut AVFormatContext,
        stream: *mut AVStream,
        frame: *mut AVFrame,
    ) -> AVRational {
        (self.av_guess_frame_rate)(ctx, stream, frame)
    }
    pub unsafe fn avcodec_version(&self) -> ::core::ffi::c_uint {
        (self.avcodec_version)()
    }
    pub unsafe fn avcodec_alloc_context3(&self, codec: *const AVCodec) -> *mut AVCodecContext {
        (self.avcodec_alloc_context3)(codec)
    }
    pub unsafe fn avcodec_free_context(&self, avctx: *mut *mut AVCodecContext) {
        (self.avcodec_free_context)(avctx)
    }
    pub unsafe fn avcodec_parameters_to_context(
        &self,
        codec: *mut AVCodecContext,
        par: *const AVCodecParameters,
    ) -> ::core::ffi::c_int {
        (self.avcodec_parameters_to_context)(codec, par)
    }
    pub unsafe fn avcodec_open2(
        &self,
        avctx: *mut AVCodecContext,
        codec: *const AVCodec,
        options: *mut *mut AVDictionary,
    ) -> ::core::ffi::c_int {
        (self.avcodec_open2)(avctx, codec, options)
    }
    pub unsafe fn avcodec_send_packet(
        &self,
        avctx: *mut AVCodecContext,
        avpkt: *const AVPacket,
    ) -> ::core::ffi::c_int {
        (self.avcodec_send_packet)(avctx, avpkt)
    }
    pub unsafe fn avcodec_receive_frame(
        &self,
        avctx: *mut AVCodecContext,
        frame: *mut AVFrame,
    ) -> ::core::ffi::c_int {
        (self.avcodec_receive_frame)(avctx, frame)
    }
    pub unsafe fn avcodec_flush_buffers(&self, avctx: *mut AVCodecContext) {
        (self.avcodec_flush_buffers)(avctx)
    }
    pub unsafe fn swscale_version(&self) -> ::core::ffi::c_uint {
        (self.swscale_version)()
    }
    pub unsafe fn sws_freeContext(&self, swsContext: *mut SwsContext) {
        (self.sws_freeContext)(swsContext)
    }
    pub unsafe fn sws_scale(
        &self,
        c: *mut SwsContext,
        srcSlice: *const *const u8,
        srcStride: *const ::core::ffi::c_int,
        srcSliceY: ::core::ffi::c_int,
        srcSliceH: ::core::ffi::c_int,
        dst: *const *mut u8,
        dstStride: *const ::core::ffi::c_int,
    ) -> ::core::ffi::c_int {
        (self.sws_scale)(c, srcSlice, srcStride, srcSliceY, srcSliceH, dst, dstStride)
    }
    pub unsafe fn sws_getCachedContext(
        &self,
        context: *mut SwsContext,
        srcW: ::core::ffi::c_int,
        srcH: ::core::ffi::c_int,
        srcFormat: AVPixelFormat,
        dstW: ::core::ffi::c_int,
        dstH: ::core::ffi::c_int,
        dstFormat: AVPixelFormat,
        flags: ::core::ffi::c_int,
        srcFilter: *mut SwsFilter,
        dstFilter: *mut SwsFilter,
        param: *const f64,
    ) -> *mut SwsContext {
        (self.sws_getCachedContext)(
            context, srcW, srcH, srcFormat, dstW, dstH, dstFormat, flags, srcFilter, dstFilter,
            param,
        )
    }
    pub unsafe fn swr_init(&self, s: *mut SwrContext) -> ::core::ffi::c_int {
        (self.swr_init)(s)
    }
    pub unsafe fn swr_alloc_set_opts2(
        &self,
        ps: *mut *mut SwrContext,
        out_ch_layout: *const AVChannelLayout,
        out_sample_fmt: AVSampleFormat,
        out_sample_rate: ::core::ffi::c_int,
        in_ch_layout: *const AVChannelLayout,
        in_sample_fmt: AVSampleFormat,
        in_sample_rate: ::core::ffi::c_int,
        log_offset: ::core::ffi::c_int,
        log_ctx: *mut ::core::ffi::c_void,
    ) -> ::core::ffi::c_int {
        (self.swr_alloc_set_opts2)(
            ps,
            out_ch_layout,
            out_sample_fmt,
            out_sample_rate,
            in_ch_layout,
            in_sample_fmt,
            in_sample_rate,
            log_offset,
            log_ctx,
        )
    }
    pub unsafe fn swr_free(&self, s: *mut *mut SwrContext) {
        (self.swr_free)(s)
    }
    pub unsafe fn swr_convert(
        &self,
        s: *mut SwrContext,
        out: *const *mut u8,
        out_count: ::core::ffi::c_int,
        in_: *const *const u8,
        in_count: ::core::ffi::c_int,
    ) -> ::core::ffi::c_int {
        (self.swr_convert)(s, out, out_count, in_, in_count)
    }
    pub unsafe fn swresample_version(&self) -> ::core::ffi::c_uint {
        (self.swresample_version)()
    }
    pub unsafe fn av_display_rotation_get(&self, matrix: *const i32) -> f64 {
        (self.av_display_rotation_get)(matrix)
    }
    pub unsafe fn av_pix_fmt_desc_get(&self, pix_fmt: AVPixelFormat) -> *const AVPixFmtDescriptor {
        (self.av_pix_fmt_desc_get)(pix_fmt)
    }
}
#[repr(C)]
pub struct AVCOL_PRI_BT2020 {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_RANGE_JPEG {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_BT2020_CL {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_BT2020_NCL {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_BT470BG {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_BT709 {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_FCC {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_SPC_SMPTE170M {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_TRC_ARIB_STD_B67 {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVCOL_TRC_SMPTE2084 {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVChannelCustom {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVChapter {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVClass {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVDISCARD_DEFAULT {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVDISCARD_NONREF {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVMEDIA_TYPE_AUDIO {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVMEDIA_TYPE_VIDEO {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVProfile {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVProgram {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVSEEK_FLAG_BACKWARD {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVSEEK_FORCE {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVSEEK_SIZE {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct AVStreamGroup {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct RcOverride {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct SwsFilter {
    _unused: [u8; 0],
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct AVIOInterruptCB {
    pub callback: Option<unsafe extern "C" fn(*mut ::core::ffi::c_void) -> ::core::ffi::c_int>,
    pub opaque: *mut ::core::ffi::c_void,
}
