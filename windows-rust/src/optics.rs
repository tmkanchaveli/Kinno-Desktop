//! Header Waterline. The only capture is an on-GPU copy of the header rail's
//! artwork, made before any buttons or text cover it. Context ownership stays
//! on the native window thread, and a shader failure leaves plain controls.
use eframe::{egui::{self,Id,Painter,Rect},egui_glow,glow::{self as gl,HasContext}};
use kinno_windows::focus;
use std::{cell::RefCell,sync::Arc};
const VERT:&str=r#"#version 330 core
out vec2 uv;
void main(){
    uv=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(uv*2.-1.,0.,1.);
}"#;
const FRAG:&str=include_str!("waterline.frag");

#[derive(Clone,Copy)]
struct Trail{origin:f32,goal:f32,started:f64}
impl Trail{
    fn settled(index:f32)->Self{Self{origin:index,goal:index,started:f64::NEG_INFINITY}}
    fn sample(self,now:f64)->(f32,f32){
        let t=((now-self.started)as f32/0.207).clamp(0.,1.);
        (self.goal+(self.origin-self.goal)*(1.-t).powi(3),t)
    }
}
#[derive(Default)]
struct State{shader:Option<Shader>,failed:bool,draws:u64,last:[f32;2]}
thread_local!{static STATE:RefCell<State>=RefCell::default();}
pub fn stats()->(bool,u64,i32,i32,[f32;2]){
    STATE.with_borrow(|s|{
        let (w,h)=s.shader.as_ref().map_or((0,0),|p|p.size);
        (s.failed,s.draws,w,h,s.last)
    })
}

pub fn header(p:&Painter,r:Rect,index:usize,count:usize,step:f32,reduced:bool,profile:usize)->bool{
    let ctx=p.ctx();
    let contrast=focus::contrast();
    let goal=index as f32;
    let id=Id::new(("waterline",profile,count,step.to_bits()));
    let now=ctx.input(|i|i.time);
    let failed=STATE.with_borrow(|s|s.failed);
    let snap=contrast||reduced||failed;
    let (x,t)=ctx.data_mut(|d|{
        let m=d.get_temp_mut_or_insert_with(id,||Trail::settled(goal));
        if snap{*m=Trail::settled(goal)}
        else if m.goal!=goal{*m=Trail{origin:m.sample(now).0,goal,started:now};}
        m.sample(now)
    });
    if contrast||failed{return false}
    if t<1.{ctx.request_repaint()}
    let centre=(x-(count as f32-1.)*0.5)*step;
    let size=r.size();
    let next=ctx.clone();
    p.add(egui::PaintCallback{rect:r,callback:Arc::new(egui_glow::CallbackFn::new(move|info,renderer|{
        let gl=renderer.gl();
        let v=info.viewport_in_pixels();
        let (w,h)=(v.width_px,v.height_px);
        if w<1||h<1||v.left_px<0||v.from_bottom_px<0{return}
        STATE.with_borrow_mut(|s|{
            if s.failed{return}
            if s.shader.is_none(){s.shader=Shader::new(gl)}
            if let Some(fx)=&mut s.shader{
                let uniform=[[size.x,size.y],[centre,step*0.5],[t*70.,1.35*(1.-t).powi(2)]];
                if fx.draw(gl,[v.left_px,v.from_bottom_px,w,h],uniform){
                    s.last=[x,t];s.draws+=1;return
                }
            }
            s.failed=true;next.request_repaint()
        })
    }))});
    true
}
pub fn destroy(gl:&gl::Context){
    if let Some(shader)=STATE.with_borrow_mut(|s|std::mem::take(s).shader){
        // SAFETY: eframe calls on_exit on the GL owner before teardown.
        unsafe{
            gl.delete_texture(shader.backdrop);
            gl.delete_vertex_array(shader.vao);
            gl.delete_program(shader.program);
        }
    }
}

struct Shader{
    program:gl::Program,
    vao:gl::VertexArray,
    backdrop:gl::Texture,
    size:(i32,i32),
    uniforms:[gl::UniformLocation;3],
}
impl Shader{
    fn new(gl:&gl::Context)->Option<Self>{
        // SAFETY: Called exclusively by egui_glow inside its current context.
        // Release temporary objects on every partial setup path.
        unsafe{
            let program=gl.create_program().ok()?;
            for (kind,source) in [(gl::VERTEX_SHADER,VERT),(gl::FRAGMENT_SHADER,FRAG)]{
                let Ok(s)=gl.create_shader(kind)else{gl.delete_program(program);return None};
                gl.shader_source(s,source);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s){
                    gl.delete_shader(s);gl.delete_program(program);return None
                }
                gl.attach_shader(program,s);gl.delete_shader(s)
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program){gl.delete_program(program);return None}
            let [Some(size),Some(centre),Some(ripple)]=["logical_size","centre_width","ripple"].map(|name|gl.get_uniform_location(program,name))else{gl.delete_program(program);return None};
            let Ok(vao)=gl.create_vertex_array()else{gl.delete_program(program);return None};
            let Ok(backdrop)=gl.create_texture()else{gl.delete_vertex_array(vao);gl.delete_program(program);return None};
            gl.active_texture(gl::TEXTURE0);
            gl.bind_texture(gl::TEXTURE_2D,Some(backdrop));
            for param in [gl::TEXTURE_MIN_FILTER,gl::TEXTURE_MAG_FILTER]{
                gl.tex_parameter_i32(gl::TEXTURE_2D,param,gl::LINEAR as i32);
            }
            for param in [gl::TEXTURE_WRAP_S,gl::TEXTURE_WRAP_T]{
                gl.tex_parameter_i32(gl::TEXTURE_2D,param,gl::CLAMP_TO_EDGE as i32);
            }
            Some(Self{program,vao,backdrop,size:(0,0),uniforms:[size,centre,ripple]})
        }
    }
    fn draw(&mut self,gl:&gl::Context,[x,y,w,h]:[i32;4],uniforms:[[f32;2];3])->bool{
        // SAFETY: The viewport comes from this frame's callback. We only
        // sample its color attachment and don't replace egui's framebuffer.
        // egui_glow rebinds its program, viewport and VAO before the labels.
        unsafe{
            gl.active_texture(gl::TEXTURE0);
            gl.bind_texture(gl::TEXTURE_2D,Some(self.backdrop));
            let changed=self.size!=(w,h);
            if changed{
                gl.tex_image_2d(gl::TEXTURE_2D,0,gl::RGBA8 as i32,w,h,0,gl::RGBA,gl::UNSIGNED_BYTE,gl::PixelUnpackData::Slice(None));
                self.size=(w,h);
            }
            gl.copy_tex_sub_image_2d(gl::TEXTURE_2D,0,0,0,x,y,w,h);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            for (loc,[a,b]) in self.uniforms.iter().zip(uniforms){gl.uniform_2_f32(Some(loc),a,b)}
            gl.draw_arrays(gl::TRIANGLES,0,3);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.bind_texture(gl::TEXTURE_2D,None);
            !changed||gl.get_error()==gl::NO_ERROR
        }
    }
}

#[test]
fn interruptible_travel_finishes_at_the_exact_tab(){
    let a=Trail{origin:0.,goal:2.,started:0.};
    let x=a.sample(0.081).0;
    assert!(x>0.&&x<2.);
    let b=Trail{origin:x,goal:0.,started:0.081};
    assert_eq!(x,b.sample(0.081).0);
    assert_eq!(b.sample(0.31),(0.,1.));
    assert_eq!(Trail::settled(1.).sample(0.),(1.,1.));
}
