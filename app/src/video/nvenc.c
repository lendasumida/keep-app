// Experimental x64 MSVC only. Compile against unmodified nvEncodeAPI.h 13.0.
#include <windows.h>
#include <unknwn.h>
#include <stdio.h>
#include <stdlib.h>
#include "nvEncodeAPI.h"

typedef struct {
    NV_ENCODE_API_FUNCTION_LIST f;
    NV_ENC_INITIALIZE_PARAMS init;
    NV_ENC_CONFIG cfg;
    void *session, *bits;
    int initialized;
    IUnknown *pending;
    NV_ENC_INPUT_PTR mapped;
    NV_ENC_REGISTERED_PTR registered;
} State;

typedef struct {
    void *device, *create;
    unsigned fps, kbps, gop, vbv, vbr, aq;
} Options;
_Static_assert(sizeof(Options)==40 && sizeof(void*)==8 && NVENCAPI_VERSION==13,"ABI");
#define API __declspec(dllexport) int
#define CHECK(expr) do { int e=(expr); if(e){fprintf(stderr,"%s: %d\n",#expr,e);return e;} } while(0)
#define CALL(fn,...) s->f.fn(s->session,__VA_ARGS__)

API close_nv(State *s) {
    int err=0;
    if (s->initialized) {
        NV_ENC_PIC_PARAMS eos={NV_ENC_PIC_PARAMS_VER};
        eos.encodePicFlags=NV_ENC_PIC_FLAG_EOS;
        err=CALL(nvEncEncodePicture,&eos);
    }
    // EOS força a saída atrasada. Só a trava síncrona confirma conclusão.
    if(s->pending && !err){
        NV_ENC_LOCK_BITSTREAM lock={NV_ENC_LOCK_BITSTREAM_VER};
        lock.outputBitstream=s->bits;
        err=CALL(nvEncLockBitstream,&lock);
        if(!err) err=CALL(nvEncUnlockBitstream,s->bits);
        if(!err) err=CALL(nvEncUnmapInputResource,s->mapped);
        if(!err) err=CALL(nvEncUnregisterResource,s->registered);
    }
    // Sem confirmação, não liberar recursos individuais ainda em uso.
    if(s->bits && !(s->pending && err)) err |= CALL(nvEncDestroyBitstreamBuffer,s->bits);
    if(s->session && s->f.nvEncDestroyEncoder(s->session)){
        // Falha terminal: reter estado e referência COM até o fim do processo.
        return -99;
    }
    if(s->pending) s->pending->lpVtbl->Release(s->pending);
    free(s);
    return err;
}

API open_nv(State **out, Options *o) {
    State *s=*out=calloc(1,sizeof(State)); // Rust owns even on failure
    if(!s) return -1;
    s->f.version=NV_ENCODE_API_FUNCTION_LIST_VER;
    typedef NVENCSTATUS (NVENCAPI *Create)(NV_ENCODE_API_FUNCTION_LIST*);
    CHECK(((Create)o->create)(&s->f));
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS p={NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER};
    p.device=o->device; p.deviceType=NV_ENC_DEVICE_TYPE_DIRECTX; p.apiVersion=NVENCAPI_VERSION;
    CHECK(s->f.nvEncOpenEncodeSessionEx(&p,&s->session));
    GUID codec=NV_ENC_CODEC_H264_GUID;
    NV_ENC_BUFFER_FORMAT formats[64];
    unsigned count=0,i;
    CHECK(CALL(nvEncGetInputFormats,codec,formats,64,&count));
    for(i=0;i<count && formats[i]!=NV_ENC_BUFFER_FORMAT_NV12;i++);
    if(i==count) return -2;
    NV_ENC_CAPS caps[]={NV_ENC_CAPS_WIDTH_MAX,NV_ENC_CAPS_HEIGHT_MAX,
        NV_ENC_CAPS_SUPPORT_CUSTOM_VBV_BUF_SIZE,NV_ENC_CAPS_SUPPORT_DYN_BITRATE_CHANGE};
    int minval[]={1920,1080,o->vbv!=0,1};
    for(i=0;i<4;i++){
        NV_ENC_CAPS_PARAM cp={NV_ENC_CAPS_PARAM_VER};
        cp.capsToQuery=caps[i];
        int value=0;
        CHECK(CALL(nvEncGetEncodeCaps,codec,&cp,&value));
        if(value<minval[i]) return -3;
    }
    NV_ENC_INITIALIZE_PARAMS *a=&s->init;
    a->version=NV_ENC_INITIALIZE_PARAMS_VER;
    a->encodeGUID=codec; a->presetGUID=NV_ENC_PRESET_P4_GUID;
    a->tuningInfo=NV_ENC_TUNING_INFO_LOW_LATENCY;
    a->encodeWidth=a->darWidth=1920; a->encodeHeight=a->darHeight=1080;
    a->frameRateNum=o->fps; a->frameRateDen=1; a->enablePTD=1;
    NV_ENC_PRESET_CONFIG preset={NV_ENC_PRESET_CONFIG_VER};
    preset.presetCfg.version=NV_ENC_CONFIG_VER;
    CHECK(CALL(nvEncGetEncodePresetConfigEx,codec,a->presetGUID,a->tuningInfo,&preset));
    s->cfg=preset.presetCfg;
    NV_ENC_CONFIG *c=a->encodeConfig=&s->cfg;
    c->profileGUID=NV_ENC_H264_PROFILE_BASELINE_GUID;
    c->frameIntervalP=1;
    c->encodeCodecConfig.h264Config.idrPeriod=c->gopLength=o->gop*o->fps;
    c->encodeCodecConfig.h264Config.repeatSPSPPS=1;
    NV_ENC_RC_PARAMS *r=&c->rcParams;
    r->rateControlMode=o->vbr?NV_ENC_PARAMS_RC_VBR:NV_ENC_PARAMS_RC_CBR;
    r->averageBitRate=r->maxBitRate=o->kbps*1000;
    r->vbvBufferSize=o->kbps*o->vbv; r->vbvInitialDelay=0;
    r->enableAQ=o->aq; r->aqStrength=0; r->enableTemporalAQ=0;
    r->enableLookahead=0; r->lookaheadDepth=0; r->zeroReorderDelay=1;
    CHECK(CALL(nvEncInitializeEncoder,a));
    s->initialized=1;
    fprintf(stderr,"accepted gop=%u rc=%d avg=%u max=%u vbv=%u AQ=%u multipass=%d\n",
        c->gopLength,r->rateControlMode,r->averageBitRate,r->maxBitRate,r->vbvBufferSize,r->enableAQ,r->multiPass);
    NV_ENC_CREATE_BITSTREAM_BUFFER b={NV_ENC_CREATE_BITSTREAM_BUFFER_VER};
    CHECK(CALL(nvEncCreateBitstreamBuffer,&b));
    s->bits=b.bitstreamBuffer;
    return 0;
}

API rate_nv(State *s,unsigned kbps){
    if(s->pending) return -5;
    NV_ENC_RECONFIGURE_PARAMS p={NV_ENC_RECONFIGURE_PARAMS_VER};
    NV_ENC_CONFIG copy=s->cfg;
    copy.rcParams.averageBitRate=copy.rcParams.maxBitRate=kbps*1000;
    p.reInitEncodeParams=s->init;
    p.reInitEncodeParams.encodeConfig=&copy;
    CHECK(CALL(nvEncReconfigureEncoder,&p));
    s->cfg=copy;
    return 0;
}

API frame_nv(State *s,void *texture,uint64_t pts,int force,unsigned char *dst,unsigned capacity,unsigned *size){
    if(s->pending) return -5;
    NV_ENC_REGISTER_RESOURCE reg={NV_ENC_REGISTER_RESOURCE_VER};
    reg.resourceType=NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    reg.resourceToRegister=texture; reg.width=1920; reg.height=1080;
    reg.bufferFormat=NV_ENC_BUFFER_FORMAT_NV12;
    CHECK(CALL(nvEncRegisterResource,&reg));
    NV_ENC_MAP_INPUT_RESOURCE map={NV_ENC_MAP_INPUT_RESOURCE_VER};
    map.registeredResource=reg.registeredResource;
    int err=CALL(nvEncMapInputResource,&map);
    if(!err){
        NV_ENC_PIC_PARAMS pic={NV_ENC_PIC_PARAMS_VER};
        pic.inputBuffer=map.mappedResource; pic.bufferFmt=map.mappedBufferFmt;
        pic.inputWidth=1920; pic.inputHeight=1080; pic.inputTimeStamp=pts;
        pic.pictureStruct=NV_ENC_PIC_STRUCT_FRAME; pic.outputBitstream=s->bits;
        pic.encodePicFlags=force?NV_ENC_PIC_FLAG_FORCEIDR:0;
        err=CALL(nvEncEncodePicture,&pic);
        if(err==NV_ENC_ERR_NEED_MORE_INPUT) goto pending;
        if(!err){
            NV_ENC_LOCK_BITSTREAM lock={NV_ENC_LOCK_BITSTREAM_VER};
            lock.outputBitstream=s->bits;
            err=CALL(nvEncLockBitstream,&lock);
            if(err) goto pending;
            if(!err){
                *size=lock.bitstreamSizeInBytes;
                if(lock.outputTimeStamp!=pts || lock.pictureType==NV_ENC_PIC_TYPE_B ||
                    !*size || *size>capacity) err=-4;
                else memcpy(dst,lock.bitstreamBufferPtr,*size);
                err |= CALL(nvEncUnlockBitstream,s->bits);
            }
        }
        err |= CALL(nvEncUnmapInputResource,map.mappedResource);
    }
    return err | CALL(nvEncUnregisterResource,reg.registeredResource);

pending:
    // Uma única saída: proibir reúso até close_nv, mesmo se o chamador soltar a textura.
    s->pending=(IUnknown*)texture;
    s->pending->lpVtbl->AddRef(s->pending);
    s->mapped=map.mappedResource;
    s->registered=reg.registeredResource;
    return err;
}
