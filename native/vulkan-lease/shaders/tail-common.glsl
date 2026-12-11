// SPDX-License-Identifier: AGPL-3.0-only
#extension GL_EXT_shader_image_load_formatted : require
layout(set=0,binding=0) readonly uniform image2D oldFrame;
layout(set=0,binding=1) readonly uniform image2D newFrame;
layout(set=0,binding=2,std430) buffer State {
    uvec4 control; // signed source dy, stream-prefix bytes, unused, unused
    // Two ACK-controlled banks of 512: fingerprints, token low/high. Then the
    // history: the same for the tile each atlas slot holds; token 0 is empty.
    uvec4 metadata[2048];
    uvec4 work[512]; // Skip=0 Fill=1 Ref=2 Qoi=3, value/token, token high, QOI length
    uint offsets[512];
    uint lookup[6144]; // 256 buckets of four candidates in the first 1024 words; with a history see ways()
    uint motion[129]; // distributed GPU-only candidate scores, never read by CPU
    uint verdict[512]; // tail-compare: serial of the last packet whose tile differed
    uint retired[512]; // tail-layout/tail-scan: atlas slot of a tile this packet retires
};
layout(set=0,binding=3,std430) buffer Encoded { uint encoded[]; };
layout(set=0,binding=4,std430) buffer Final { uint outputWords[]; };
// The history's pixels: 1024 slots of 64x64 words, one word a pixel.
// Written and read on the GPU only. Without a history it is one unused page.
layout(set=0,binding=5,std430) buffer Atlas { uint atlas[]; };
layout(push_constant) uniform TailParams {
    uint width; uint height; uint serial; uint flags;
    // `settled` (history): the newest serial whose tokens have been on the
    // screen long enough to be worth keeping when their tiles leave.
    uint readBank; uint writeBank; uint settled; uint spare1;
    uvec4 video; uvec4 previousVideo;
    // History (flag 32): first atlas slot this packet may fill, the oldest
    // serial whose tokens the receiver is known to still hold, the first
    // serial of the run of scroll packets before this one (this serial if the
    // last packet was none), and the atlas size in words less one.
    uint head; uint oldest; uint gesture; uint cells;
} p;
const uint SLOT_WORDS=4104u;
// tail-segments keeps a tile's lanes apart for tail-emit: sixteen staged words
// per lane, then one word per lane holding its byte offset and byte count.
const uint STAGE_WORDS=4352u;
bool acknowledged() { return (p.flags&1u)!=0u; }
uint columns() { return (p.width+63u)/64u; }
uint tiles() { return columns()*((p.height+63u)/64u); }
uvec2 origin(uint tile) { return uvec2(tile%columns(),tile/columns())*64u; }
uvec2 extent(uint tile) { return min(uvec2(64),uvec2(p.width,p.height)-origin(tile)); }
uint pixel(vec4 value) { return packUnorm4x8(vec4(value.rgb,1)); }
// Whether `matched` of the 256 motion samples make the vertical offset `dy`
// worth predicting: three quarters of those it can explain, and 24 more than
// match in place. A sample whose source row at `dy` lies outside the frame
// cannot be explained by any content, so the |dy| rows a scroll exposes are
// not counted against it; with them counted, a one-tile scroll under a static
// band of a hundred rows fell below three quarters of all samples at 720 rows.
bool scroll_explains(int dy,uint matched,uint still) {
    return matched*p.height>=192u*(p.height-uint(abs(dy))) && matched>=still+24u;
}
uint mix32(uint v) { v^=v>>16; v*=0x7feb352du; v^=v>>15; v*=0x846ca68bu; return v^(v>>16); }
// One tile encodes to at most 256 lanes of 64 bytes plus its 22-byte QOI frame.
// The loops that walk an encoded tile take their length from GPU memory; this
// bound keeps every such loop short whatever that memory holds.
const uint MAX_QOI_BYTES=16406u;
// V3D runs a compute shader with QPU threading only if no TMU access takes
// more than four writes, and a four-word store takes five. The memory barrier
// costs nothing and keeps the compiler from merging the two stores again.
void set_work(uint tile,uvec4 value) { work[tile].xy=value.xy; memoryBarrierBuffer(); work[tile].zw=value.zw; }
void set_metadata(uint at,uvec4 value) { metadata[at].xy=value.xy; memoryBarrierBuffer(); metadata[at].zw=value.zw; }
// work[tile].x is the tile's mode in its low byte. Bit 8 (classification)
// says that the tile does not keep the cache entry of the acknowledged tile
// at its position, and bit 9 (the scan stage, with a history) that this
// packet retires that tile into the atlas.
const uint LEAVES=256u;
const uint RETIRED=512u;
uint frame_size(uint tile) {
    uint mode=work[tile].x&255u;
    return mode==0u?0u:mode==1u?14u:mode==2u?18u:22u+min(work[tile].w,MAX_QOI_BYTES);
}
// ---- History: tiles the receiver still caches although they left the screen.
//
// Without flag 32 nothing below changes what a packet contains: the lookup is
// the 256 buckets filled in arrival order, every candidate is a tile of the
// acknowledged frame and no tile is retired.
//
// With it, a candidate id below 512 is a tile of the acknowledged frame and
// 512+slot is an atlas slot, each kind in a lookup table of its own, so that
// a tile that is both on the screen and in the history takes no way from
// another. The stages keep readers and writers apart: the first stage of a
// packet fills the lookup from the acknowledged bank and the history;
// classification reads lookup, history and atlas; the scan stage decides
// which acknowledged tiles are retired and gives them atlas slots; the stream
// stage, after everything that reads them, copies those tiles into the atlas
// and writes their history entries.
const uint EMPTY=0xffffffffu;
const uint HISTORY=1024u;
// The history's entries follow the two banks in `metadata`.
const uint HISTORY_AT=1024u;
bool remembers() { return (p.flags&32u)!=0u; }
// Ways of a bucket of acknowledged tiles. With a history there are eight, in
// the first 2048 words, and the 256 buckets of atlas slots follow with
// sixteen ways each: 510 tiles are two a bucket on average and 1024 slots
// four, and an entry that finds its bucket full is dropped.
const uint KEPT_WAYS=16u;
uint ways() { return remembers()?8u:4u; }
uint bucket(uint x) { return ((p.flags&4u)!=0u?0u:x&255u)*ways(); }
uint kept_bucket(uint x) { return 2048u+((p.flags&4u)!=0u?0u:x&255u)*KEPT_WAYS; }
// The candidates of fingerprint word `x`, in the order they are tried: the
// acknowledged tiles, then the atlas slots.
uint probes() { return remembers()?ways()+KEPT_WAYS:ways(); }
uint probe(uint x,uint i) { return lookup[i<ways()?bucket(x)+i:kept_bucket(x)+i-ways()]; }
// The atlas word of pixel `at` of a slot; a word is `pixel()` of the texel,
// its stored bytes, which are the bytes the QOI stages encode: equal words
// are equal decoded pixels. The mask keeps every index inside the buffer
// whatever a slot or an id holds.
uint cell(uint slot,ivec2 at) { return (slot*4096u+uint(at.y*64+at.x))&p.cells; }
// Fingerprint and token of a candidate.
uvec4 entry(uint id) { return metadata[id<512u?p.readBank*512u+id:(512u+id)&2047u]; }
// A token's first word is one more than the tile that defined it, and every
// tile that later took the token by reference has that tile's size.
uvec2 entry_extent(uint id,uvec4 m) { return extent(id<512u?id:m.z-1u); }
// Whether the receiver can still hold the cache entry of metadata `m`: it is
// an entry at all and not older than the sender may reference (see
// `Ledger` in src/tail/history.rs for how `oldest` follows the receiver).
bool live(uvec4 m) { return m.z!=0u && m.w>=p.oldest; }
// Inserts `id` so that a bucket ends up holding its smallest ids in
// ascending order whatever the order of the insertions: each way keeps the
// smaller of what it held and what arrives and passes the larger one on, so
// the ids that pass a way are all but its smallest. An id that passes the
// last way is dropped, which is a miss for it and nothing else.
void lookup_insert(uint at,uint count,uint id) {
    for (uint way=0u;way<count;way++) {
        uint held=atomicMin(lookup[at+way],id);
        if (held==EMPTY) break;
        id=max(held,id);
    }
}
// First half of the lookup stage, before its barrier.
void lookup_clear(uint lane) {
    for (uint i=lane;i<(remembers()?6144u:1024u);i+=256u) lookup[i]=EMPTY;
    // A refresh makes the receiver empty its cache, so it empties the history.
    // This is also what defines the history's memory before its first use.
    if (remembers() && (p.flags&2u)!=0u) for (uint i=lane;i<HISTORY;i+=256u) metadata[HISTORY_AT+i].zw=uvec2(0);
}
// Second half, after the barrier.
void lookup_fill(uint lane) {
    if (!acknowledged()) return;
    for (uint tile=lane;tile<tiles();tile+=256u) {
        uvec4 m=metadata[p.readBank*512u+tile];
        if (m.z==0u) continue; // Fill/scroll-only content is not a client QOI cache entry.
        if (remembers()) { if (live(m)) lookup_insert(bucket(m.x),ways(),tile); continue; }
        uint at=bucket(m.x);
        for (uint way=0u;way<4u;way++) if (atomicCompSwap(lookup[at+way],EMPTY,tile)==EMPTY) break;
    }
    if (remembers()) for (uint slot=lane;slot<HISTORY;slot+=256u) {
        uvec4 m=metadata[HISTORY_AT+slot];
        if (live(m)) lookup_insert(kept_bucket(m.x),KEPT_WAYS,512u+slot);
    }
}
// Whether this packet retires the acknowledged tile at `tile`, which then
// gets bit 9 of its work word: it has a cache entry the receiver still holds,
// the tile does not keep that entry (a reference to that very entry keeps
// it), and the history does not hold it already. One lane a tile, in the
// scan stage, so that classification carries none of it.
//
// Only tiles of the read bank are retired: the frame this packet is encoded
// against, whose pixels `oldFrame` holds at that position. With one packet in
// flight the receiver has accepted that frame. With two it is the frame of
// the packet written just before, and the receiver applies packets in order
// and none after one it could not apply until a refresh, which empties the
// history (lookup_clear). Either way the receiver has accepted the packet
// that carried an entry before it applies a packet that references the
// entry. So a history entry is referenceable as soon as it exists, and it
// stays valid if the packet that retired it is dropped or lost: what it
// names was never part of that packet.
//
// A tile defined only a moment ago is not retired (`settled`): the frames
// of an animation would each cost a tile copy and push everything else out
// of the ring, to keep tiles that are not coming back.
//
// A scroll that is no whole tile leaves every tile's pixels between grid
// positions. Tiles defined before the run of scroll packets are retired, in
// case their frame returns; the strips defined by the run itself are not:
// they could only match after a return to the same offset, and retiring them
// would spend a tile copy a strip tile and push older entries out.
bool retires(uint tile) {
    if ((p.flags&33u)!=33u) return false;
    uvec4 w=work[tile];
    if ((w.x&LEAVES)==0u) return false;
    uvec4 m=metadata[p.readBank*512u+tile];
    if (!live(m) || m.w>p.settled || ((w.x&255u)==2u && all(equal(m.zw,w.yz)))) return false;
    int dy=int(control.x);
    if (dy!=0 && abs(dy)!=64 && m.w>=p.gesture) return false;
    uint at=kept_bucket(m.x);
    for (uint way=0u;way<KEPT_WAYS;way++) {
        uint id=lookup[at+way];
        if (id!=EMPTY && all(equal(metadata[(512u+id)&2047u].zw,m.zw))) return false;
    }
    work[tile].x=w.x|RETIRED;
    return true;
}
// Copies this lane's sixteen pixels of the acknowledged tile at `tile` into
// its atlas slot; lane 0 also writes the slot's history entry. A lane past
// the edge of a partial tile repeats the edge pixel into the edge pixel's
// own word.
void retain(uint tile,uint lane) {
    uint slot=retired[tile]&1023u;
    ivec2 corner=ivec2(origin(tile)),limit=ivec2(extent(tile))-1,id=ivec2(lane&15u,lane>>4);
    // The bound is no constant, so the V3D compiler keeps the loop a loop:
    // unrolled, it takes the stream stages off their default compile strategy.
    int rows=remembers()?64:0;
    for (int y=0;y<rows;y+=16) for (int x=0;x<rows;x+=16) {
        ivec2 at=min(id+ivec2(x,y),limit);
        atlas[cell(slot,at)]=pixel(imageLoad(oldFrame,corner+at));
    }
    if (lane==0u) set_metadata(HISTORY_AT+slot,metadata[p.readBank*512u+tile]);
}
// tail-layout and tail-scan run one prefix scan for two sums: a tile's bytes
// in the stream in the low 23 bits and whether it is retired above them. All
// tiles of the largest frame together stay below 2^23 bytes (510 tiles of at
// most 16428), so the sums cannot meet.
const uint STREAM_BITS=23u;
const uint STREAM_MASK=0x7fffffu;
uint scan_term(uint tile) { return frame_size(tile)|uint(retires(tile))<<STREAM_BITS; }
