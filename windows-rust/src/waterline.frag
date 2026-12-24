#version 330 core
// The existing desktop Waterline implementation credits its capsule,
// height and two-light design to Nimbus UI by guglielmogiannattasio.it.
// This port operates only on the rail's backing pixels, before the inputs.
uniform sampler2D backdrop;
uniform vec2 logical_size;
uniform vec2 centre_width;
uniform vec2 ripple;
in vec2 uv;
out vec4 color;

float capsule(vec2 p, float half_width, float radius) {
    return length(vec2(max(0., abs(p.x) - max(0.,half_width-radius)),p.y))-radius;
}
float lens(float d,float width) {
    float q=clamp(1.+d/width,0.,1.);
    return sqrt(max(1.-q*q,0.));
}
vec2 distance_field(vec2 p) {
    return vec2(capsule(p,logical_size.x*.5,logical_size.y*.5),
                capsule(p-vec2(centre_width.x,0.),centre_width.y,21.));
}
float height_at(vec2 p) {
    vec2 d=distance_field(p);
    float x=length(p-vec2(centre_width.x,0.))-ripple.x;
    float wave=ripple.y*sin(x*.29)*exp(-x*x/520.);
    return 2.7*lens(d.x,14.)+7.*lens(d.y,11.)+wave*smoothstep(0.,7.,-d.x);
}
void main(){
    vec2 p=(uv-.5)*logical_size;
    vec2 d=distance_field(p);
    float aa=.72*logical_size.y/float(textureSize(backdrop,0).y);
    float cover=1.-smoothstep(-aa,aa,d.x);
    if(cover<=0.) discard;
    float selected=1.-smoothstep(-aa,aa,d.y);
    vec3 normal=normalize(vec3(height_at(p-vec2(.5,0.))-height_at(p+vec2(.5,0.)),
                               height_at(p-vec2(0.,.5))-height_at(p+vec2(0.,.5)),1.));
    vec2 at=uv-normal.xy*(7.+height_at(p))/logical_size;
    vec2 halo=normal.xy*.48/logical_size;
    vec3 scene=vec3(texture(backdrop,at+halo).r,texture(backdrop,at).g,texture(backdrop,at-halo).b);
    vec3 transmitted=scene/(1.+1.55*max(scene.r,max(scene.g,scene.b)));
    vec3 neutral=mix(vec3(.050,.068,.092),vec3(.153,.179,.209),uv.y);
    vec3 orange=mix(vec3(.896,.240,.013),vec3(1.,.416,.044),uv.y);
    vec3 rail=neutral*.63+transmitted*.73;
    vec3 pill=orange*.693+transmitted*.62;
    vec3 surface=mix(rail,pill,selected);
    float fres=clamp((1.-normal.z)*4.,0.,1.);
    float shine=pow(max(reflect(-normalize(vec3(-.4,.77,.84)),normal).z,0.),62.);
    float low=pow(max(reflect(-normalize(vec3(.56,-.72,.7)),normal).z,0.),22.);
    float rim=max(.62*(1.-smoothstep(.1,1.38,abs(d.x))),1.-smoothstep(0.,1.32,abs(d.y)));
    float highlight=rim*clamp(.13+.9*shine+.33*low+.19*fres,0.,.77);
    highlight*=smoothstep(11.,15.,abs(p.y)) + .38*(1.-smoothstep(1.,2.,abs(d.x)));
    surface=mix(surface,vec3(1.,.967,.915),min(highlight,.8));
    color=vec4(surface*cover,cover);
}
