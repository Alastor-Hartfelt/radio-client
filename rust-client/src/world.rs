use std::collections::HashMap;

pub type BlockState = u32;
pub const AIR: BlockState = 0;

pub struct World {
    sections: HashMap<(i32,i32,i32), Box<[BlockState;4096]>>,
}
impl Default for World {
    fn default() -> Self { Self { sections: HashMap::new() } }
}
fn locate(x:i32,y:i32,z:i32) -> ((i32,i32,i32),usize) {
    let key = (x.div_euclid(16),y.div_euclid(16),z.div_euclid(16));
    let index = (y.rem_euclid(16)*256 + z.rem_euclid(16)*16 + x.rem_euclid(16)) as usize;
    (key,index)
}
impl World {
    pub fn block(&self,x:i32,y:i32,z:i32) -> BlockState {
        let (key,i)=locate(x,y,z);
        self.sections.get(&key).map_or(AIR, |s| s[i])
    }
    pub fn set_block(&mut self,x:i32,y:i32,z:i32,state:BlockState) {
        let (key,i)=locate(x,y,z);
        if state == AIR && !self.sections.contains_key(&key) { return; }
        self.sections.entry(key).or_insert_with(|| Box::new([AIR;4096]))[i]=state;
    }
    /// A missing section is implicit air. Meshing can skip it without 4,096
    /// individual World lookups, but collision uses column residency instead.
    pub(crate) fn section(&self, [x, y, z]: [i32; 3]) -> Option<&[BlockState; 4096]> {
        self.sections.get(&(x, y, z)).map(Box::as_ref)
    }

    pub(crate) fn section_blocks(&self) -> impl Iterator<Item = ([i32; 3], &[BlockState; 4096])> {
        self.sections.iter().map(|(&(x, y, z), blocks)| ([x, y, z], blocks.as_ref()))
    }

    /// Move section storage, without copying voxels. Cache callers must validate
    /// the incoming section ownership/ranges before replacing old data.
    pub(crate) fn append_sections(&mut self, other: Self) {
        self.sections.extend(other.sections);
    }
    pub fn unload_column(&mut self,x:i32,z:i32) {
        self.sections.retain(|&(cx,_,cz),_| cx != x || cz != z);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries() {
        let mut w=World::default();
        for (i,x) in [-17,-16,-1,0,15,16].into_iter().enumerate() {
            w.set_block(x,-1,16,i as u32+1);
        }
        for (i,x) in [-17,-16,-1,0,15,16].into_iter().enumerate() {
            assert_eq!(w.block(x,-1,16),i as u32+1);
        }
        w.unload_column(-1,1);
        assert_eq!(w.block(-1,-1,16),AIR);
        assert_ne!(w.block(0,-1,16),AIR);
    }
}
