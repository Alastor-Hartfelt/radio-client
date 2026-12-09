#[derive(Debug,Clone,Copy)]
pub struct Camera { pub position:[f32;3], pub yaw:f32, pub pitch:f32 }
impl Default for Camera {
    fn default()->Self { Self {position:[0.0,2.0,5.0],yaw:0.0,pitch:0.0} }
}
impl Camera {
    pub fn look(&mut self,dx:f32,dy:f32){
        if dx.is_finite() && dy.is_finite(){
            self.yaw=(self.yaw+dx*0.002).rem_euclid(std::f32::consts::TAU);
            self.pitch=(self.pitch-dy*0.002).clamp(-1.55334,1.55334);
        }
    }
    pub fn forward(&self)->[f32;3]{
        [self.yaw.sin()*self.pitch.cos(),self.pitch.sin(),-self.yaw.cos()*self.pitch.cos()]
    }
    pub fn move_horizontal(&mut self,side:f32,forward:f32,distance:f32){
        self.position[0]+=(self.yaw.cos()*side+self.yaw.sin()*forward)*distance;
        self.position[2]+=(self.yaw.sin()*side-self.yaw.cos()*forward)*distance;
    }
    /// Camera-space coordinates, with positive depth in front of the camera.
    pub fn view(&self,p:[f32;3])->[f32;3]{
        let d=[p[0]-self.position[0],p[1]-self.position[1],p[2]-self.position[2]];
        let f=self.forward();
        let r=[self.yaw.cos(),0.0,self.yaw.sin()];
        let u=[-self.yaw.sin()*self.pitch.sin(),self.pitch.cos(),self.yaw.cos()*self.pitch.sin()];
        let dot=|a:[f32;3]|a[0]*d[0]+a[1]*d[1]+a[2]*d[2];
        [dot(r),dot(u),dot(f)]
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn forward_and_pitch(){
        let mut c=Camera::default();
        assert_eq!(c.view([0.0,2.0,0.0]),[0.0,0.0,5.0]);
        c.move_horizontal(0.0,1.0,2.0);
        assert_eq!(c.position,[0.0,2.0,3.0]);
        c.look(0.0,100000.0);
        assert!(c.pitch > -std::f32::consts::FRAC_PI_2);
    }
}
