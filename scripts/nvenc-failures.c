// Teste isolado: nenhuma DLL ou GPU.
#include <assert.h>
#include <unknwn.h>
#include "../app/src/video/nvenc.c"

static int scenario, refs, flushed, completed, unmapped, removed, destroyed;
static ULONG STDMETHODCALLTYPE retain(IUnknown *p){ return ++refs; }
static ULONG STDMETHODCALLTYPE release(IUnknown *p){ return --refs; }
static IUnknownVtbl vt={NULL,retain,release};
static IUnknown texture={&vt};
static NVENCSTATUS NVENCAPI reg(void *p,NV_ENC_REGISTER_RESOURCE *r){
    r->registeredResource=p; return 0;
}
static NVENCSTATUS NVENCAPI map(void *p,NV_ENC_MAP_INPUT_RESOURCE *m){
    m->mappedResource=p; return 0;
}
static NVENCSTATUS NVENCAPI encode(void *p,NV_ENC_PIC_PARAMS *pic){
    if(pic->encodePicFlags & NV_ENC_PIC_FLAG_EOS){
        flushed++;
        return scenario==4?NV_ENC_ERR_GENERIC:NV_ENC_SUCCESS;
    }
    return scenario==1?NV_ENC_ERR_NEED_MORE_INPUT:NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI lock(void *p,NV_ENC_LOCK_BITSTREAM *b){
    if(!flushed || scenario==3 || scenario==5)return NV_ENC_ERR_LOCK_BUSY;
    completed++; return 0;
}
static NVENCSTATUS NVENCAPI unlock(void *p,void *b){assert(completed);return 0;}
static NVENCSTATUS NVENCAPI unmap(void *p,void *b){assert(completed);unmapped++;return 0;}
static NVENCSTATUS NVENCAPI remove_reg(void *p,void *b){assert(unmapped);removed++;return 0;}
static NVENCSTATUS NVENCAPI bits(void *p,void *b){assert(removed);return 0;}
static NVENCSTATUS NVENCAPI destroy(void *p){
    assert(refs>0 && flushed==1);
    destroyed++;
    return scenario==5?NV_ENC_ERR_GENERIC:NV_ENC_SUCCESS;
}
int main(void){
    for(scenario=1;scenario<=5;scenario++){
        refs=1; flushed=completed=unmapped=removed=destroyed=0;
        State *s=calloc(1,sizeof(*s));
        s->initialized=1; s->session=s->bits=s;
        s->f.nvEncRegisterResource=reg; s->f.nvEncMapInputResource=map;
        s->f.nvEncEncodePicture=encode; s->f.nvEncLockBitstream=lock;
        s->f.nvEncUnlockBitstream=unlock; s->f.nvEncUnmapInputResource=unmap;
        s->f.nvEncUnregisterResource=remove_reg; s->f.nvEncDestroyBitstreamBuffer=bits;
        s->f.nvEncDestroyEncoder=destroy;
        unsigned size=0;
        assert(frame_nv(s,&texture,0,0,NULL,0,&size)!=0);
        release(&texture);
        assert(refs==1 && !unmapped && !removed);
        assert(frame_nv(s,&texture,0,0,NULL,0,&size)!=0);
        int status=close_nv(s);
        assert((status!=0)==(scenario>=3));
        assert(destroyed==1 && refs==(scenario==5) && removed==(scenario<3));
        if(scenario==5){
            assert(status==-99);
            release(&texture); // apenas o simulador pode garantir que não há GPU pendente
            free(s);
        }
    }
    puts("5 falhas simuladas: OK");
}
