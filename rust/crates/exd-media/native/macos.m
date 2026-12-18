// AVFoundation opens local files. VideoToolbox decodes compressed samples with
// hardware required. CVPixelBuffers cross the bridge at +1 ownership.
#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <Metal/Metal.h>
#import <VideoToolbox/VideoToolbox.h>
#import <mach/mach.h>
#include <math.h>
#include <malloc/malloc.h>
#include <sys/resource.h>

typedef struct {
    uint32_t width;
    uint32_t height;
    uint32_t uvWidth;
    uint32_t uvHeight;
    uint32_t pixelFormat;
    uint32_t bt709;
    uint64_t bytes;
    double pts;
} ExdFrameInfo;

@interface ExdVideoReader : NSObject {
@public
    AVAssetReader *reader;
    AVAssetReaderTrackOutput *track;
    VTDecompressionSessionRef decoder;
    NSMutableArray<NSDictionary *> *frames;
    BOOL ended;
    BOOL hardware;
    uint32_t codec;
}
@end

@implementation ExdVideoReader
- (void)dealloc {
    [reader cancelReading];
    if (decoder) {
        VTDecompressionSessionWaitForAsynchronousFrames(decoder);
        VTDecompressionSessionInvalidate(decoder);
        CFRelease(decoder);
    }
}
@end

static NSURL *local_url(const char *path) {
    NSString *file = [[NSString alloc] initWithUTF8String:path];
    return file ? [NSURL fileURLWithPath:file isDirectory:NO] : nil;
}

void *exd_video_open(const char *path, double seek, int32_t *error) {
    @autoreleasepool {
        *error = -1;
        NSURL *url = local_url(path);
        if (!url) return NULL;
        AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:nil];
        dispatch_semaphore_t ready = dispatch_semaphore_create(0);
        __block AVAssetTrack *video = nil;
        [asset loadTracksWithMediaType:AVMediaTypeVideo completionHandler:^(NSArray<AVAssetTrack *> *items, NSError *failure) {
            if (!failure) video = items.firstObject;
            dispatch_semaphore_signal(ready);
        }];
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) || !video) {
            return NULL;
        }
        NSError *failure = nil;
        AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:&failure];
        if (!reader) return NULL;
        AVAssetReaderTrackOutput *track = [[AVAssetReaderTrackOutput alloc] initWithTrack:video outputSettings:nil];
        track.alwaysCopiesSampleData = NO;
        if (![reader canAddOutput:track]) return NULL;
        [reader addOutput:track];
        // Older SDK hosts still use timeRange. Starting before the target lets
        // the decoder receive reference frames before presenting the seek.
        if (seek > 4.) {
            reader.timeRange = CMTimeRangeMake(CMTimeMakeWithSeconds(seek - 4., 600), kCMTimePositiveInfinity);
        }
        if (![reader startReading]) return NULL;

        ExdVideoReader *state = [[ExdVideoReader alloc] init];
        state->reader = reader;
        state->track = track;
        state->frames = [NSMutableArray array];
        *error = 0;
        return (void *)CFBridgingRetain(state);
    }
}

static OSStatus start_decoder(ExdVideoReader *state, CMVideoFormatDescriptionRef format) {
    uint32_t codec = CMFormatDescriptionGetMediaSubType(format);
    CMVideoDimensions size = CMVideoFormatDescriptionGetDimensions(format);
    if ((codec != kCMVideoCodecType_H264 && codec != kCMVideoCodecType_HEVC)
        || size.width < 1 || size.height < 1
        || size.width > 4096 || size.height > 4096
        || (int64_t)size.width * size.height > 9000000) {
        return kVTVideoDecoderUnsupportedDataFormatErr;
    }
    NSDictionary *specification = @{
        (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: @YES,
        (__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: @YES
    };
    NSDictionary *output = @{
        (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
        (__bridge NSString *)kCVPixelBufferMetalCompatibilityKey: @YES,
        (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}
    };
    // On NVMTL hosts VideoToolbox initializes its hardware decoder lazily:
    // the first request can report kVTCouldNotFindVideoDecoderErr or select
    // software even when a hardware-only session is requested. Retry briefly
    // and always reject a session unless the hardware property is true.
    OSStatus status = kVTCouldNotFindVideoDecoderErr;
    BOOL hardware = NO;
    for (int attempt = 0; attempt < 3 && !hardware; ++attempt) {
        if (state->decoder) {
            VTDecompressionSessionInvalidate(state->decoder);
            CFRelease(state->decoder);
            state->decoder = NULL;
        }
        status = VTDecompressionSessionCreate(kCFAllocatorDefault, format,
            (__bridge CFDictionaryRef)specification, (__bridge CFDictionaryRef)output, NULL, &state->decoder);
        if (status != noErr || !state->decoder) continue;
        CFTypeRef accelerated = NULL;
        OSStatus propStatus = VTSessionCopyProperty(state->decoder,
            kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, kCFAllocatorDefault, &accelerated);
        hardware = propStatus == noErr && accelerated && CFEqual(accelerated, kCFBooleanTrue);
        if (accelerated) CFRelease(accelerated);
    }
    if (!hardware || !state->decoder) {
        if (state->decoder) {
            VTDecompressionSessionInvalidate(state->decoder);
            CFRelease(state->decoder);
            state->decoder = NULL;
        }
        return status != noErr ? status : kVTCouldNotFindVideoDecoderErr;
    }
    state->hardware = YES;
    state->codec = codec;
    return noErr;
}

void *exd_video_next(void *handle, double minimum, ExdFrameInfo *info, int32_t *error) {
    @autoreleasepool {
        ExdVideoReader *state = (__bridge ExdVideoReader *)handle;
        *error = 0;
        // Cap work per call. Each sample's callback finishes before another
        // sample is submitted, keeping VideoToolbox's reorder queue bounded.
        for (int n = 0; n < 240; ++n) {
            if (state->frames.count) {
                NSDictionary *first = state->frames.firstObject;
                [state->frames removeObjectAtIndex:0];
                double pts = [first[@"pts"] doubleValue];
                if (pts + 0.055 < minimum) continue;
                CVPixelBufferRef pixel = (__bridge CVPixelBufferRef)first[@"pixel"];
                OSType format = CVPixelBufferGetPixelFormatType(pixel);
                if ((format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                    && format != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
                    || CVPixelBufferGetPlaneCount(pixel) != 2) {
                    *error = kVTVideoDecoderUnsupportedDataFormatErr;
                    return NULL;
                }
                info->width = (uint32_t)CVPixelBufferGetWidthOfPlane(pixel, 0);
                info->height = (uint32_t)CVPixelBufferGetHeightOfPlane(pixel, 0);
                info->uvWidth = (uint32_t)CVPixelBufferGetWidthOfPlane(pixel, 1);
                info->uvHeight = (uint32_t)CVPixelBufferGetHeightOfPlane(pixel, 1);
                info->bytes = CVPixelBufferGetDataSize(pixel);
                info->pixelFormat = format;
                CFTypeRef matrix = CVBufferCopyAttachment(pixel, kCVImageBufferYCbCrMatrixKey, NULL);
                info->bt709 = matrix ? CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2) : info->width >= 720;
                if (matrix) CFRelease(matrix);
                info->pts = pts;
                return (void *)CVPixelBufferRetain(pixel);
            }
            if (state->ended) return NULL;
            CMSampleBufferRef sample = [state->track copyNextSampleBuffer];
            if (!sample) {
                state->ended = YES;
                if (state->decoder) {
                    VTDecompressionSessionFinishDelayedFrames(state->decoder);
                    VTDecompressionSessionWaitForAsynchronousFrames(state->decoder);
                }
                continue;
            }
            CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
            CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
            if (!format || !block || CMBlockBufferGetDataLength(block) == 0) {
                // AVAssetReader may emit an empty boundary sample before the
                // first compressed sample. It carries no video payload.
                CFRelease(sample);
                continue;
            }
            if (!state->decoder) {
                *error = start_decoder(state, format);
                if (*error != noErr) {
                    CFRelease(sample);
                    return NULL;
                }
            }
            NSMutableArray *frames = state->frames;
            __block OSStatus callbackError = noErr;
            OSStatus status = VTDecompressionSessionDecodeFrameWithOutputHandler(state->decoder, sample,
                kVTDecodeFrame_EnableTemporalProcessing, NULL, ^(OSStatus code, VTDecodeInfoFlags flags,
                    CVImageBufferRef pixel, CMTime time, CMTime frameDuration) {
                    (void)flags;
                    (void)frameDuration;
                    @synchronized(frames) {
                        if (code != noErr) callbackError = code;
                        if (pixel && code == noErr && frames.count < 12) {
                            const double secs = CMTimeGetSeconds(time);
                            [frames addObject:@{@"pixel": (__bridge id)pixel,
                                @"pts": @(isfinite(secs) ? secs : 0.)}];
                        }
                    }
                });
            CFRelease(sample);
            VTDecompressionSessionWaitForAsynchronousFrames(state->decoder);
            if (status != noErr || callbackError != noErr) {
                *error = status != noErr ? status : callbackError;
                return NULL;
            }
        }
        *error = -2;
        return NULL;
    }
}

uint32_t exd_video_codec(void *handle) {
    return ((__bridge ExdVideoReader *)handle)->codec;
}

bool exd_video_hardware(void *handle) {
    return ((__bridge ExdVideoReader *)handle)->hardware;
}

void exd_native_release(void *handle) {
    if (handle) CFRelease(handle);
}

void *exd_texture_cache(void *device) {
    CVMetalTextureCacheRef cache = NULL;
    if (CVMetalTextureCacheCreate(kCFAllocatorDefault, NULL, (__bridge id<MTLDevice>)device,
        NULL, &cache) != kCVReturnSuccess) return NULL;
    return cache;
}

void exd_texture_flush(void *cache) {
    CVMetalTextureCacheFlush(cache, 0);
}

void *exd_texture_plane(void *cache, void *pixel, size_t plane) {
    CVMetalTextureRef texture = NULL;
    CVReturn status = CVMetalTextureCacheCreateTextureFromImage(
        kCFAllocatorDefault, cache, pixel, NULL,
        plane == 0 ? MTLPixelFormatR8Unorm : MTLPixelFormatRG8Unorm,
        CVPixelBufferGetWidthOfPlane(pixel, plane),
        CVPixelBufferGetHeightOfPlane(pixel, plane), plane, &texture);
    return status == kCVReturnSuccess ? texture : NULL;
}

void *exd_texture_retain_metal(void *plane) {
    return (void *)CFBridgingRetain(CVMetalTextureGetTexture(plane));
}

void *exd_audio_open(const char *path, const uint8_t *data, size_t length) {
    @autoreleasepool {
        AVAudioPlayer *player = data
            ? [[AVAudioPlayer alloc] initWithData:[NSData dataWithBytes:data length:length] error:nil]
            : [[AVAudioPlayer alloc] initWithContentsOfURL:local_url(path) error:nil];
        if (!player) return NULL;
        player.enableRate = YES;
        return (void *)CFBridgingRetain(player);
    }
}

bool exd_audio_apply(void *handle, bool play, double position, float rate, float volume) {
    @autoreleasepool {
        AVAudioPlayer *player = (__bridge AVAudioPlayer *)handle;
        player.volume = volume;
        player.rate = rate;
        if (position >= 0.) player.currentTime = fmin(position, player.duration);
        if (play) return player.isPlaying || [player play];
        [player pause];
        return true;
    }
}

double exd_audio_duration(void *handle) {
    return ((__bridge AVAudioPlayer *)handle).duration;
}

void exd_usage(uint64_t *rss, uint64_t *peak, double *cpu) {
    struct mach_task_basic_info task = {0};
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&task, &count) == KERN_SUCCESS)
        *rss = task.resident_size;
    struct rusage usage;
    if (getrusage(RUSAGE_SELF, &usage) == 0) {
        *peak = usage.ru_maxrss;
        *cpu = usage.ru_utime.tv_sec + usage.ru_utime.tv_usec / 1.e6
            + usage.ru_stime.tv_sec + usage.ru_stime.tv_usec / 1.e6;
    }
}

void exd_release_memory(void) {
    malloc_zone_pressure_relief(NULL, 0);
}
