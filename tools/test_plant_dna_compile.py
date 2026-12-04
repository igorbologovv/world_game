"""Synthetic topology checks for the Plant DNA compiler."""
import unittest
import numpy as np
from plant_dna_compile import Primitive, fit, tube_faces, blade_faces, components, surface_samples

def primitive(positions, faces):
    return Primitive({"material_id":0},np.array(positions,dtype=float),np.array(faces),None,0)

class FitTests(unittest.TestCase):
    def test_closed_tapered_tube(self):
        points=[(r*np.cos(a),y,r*np.sin(a)) for y,r in [(0,.02),(.1,.015),(.2,.01)] for a in np.arange(6)*np.pi/3]
        p=primitive(points,tube_faces(3,6,True))
        fitted=fit(p,1e-7)
        self.assertEqual(fitted["kind"],"tube")
        np.testing.assert_allclose([s["radius"] for s in fitted["sections"]],[.02,.015,.01])
        self.assertTrue(np.isfinite(surface_samples(fitted)).all())

    def test_folded_blade(self):
        points=[(0,0,0),(-.03,.04,0),(0,.04,.01),(.02,.04,0),(0,.1,0)]
        p=primitive(points,blade_faces([[0]*3,[1,2,3],[4]*3]))
        fitted=fit(p,1e-7)
        self.assertEqual(fitted["kind"],"blade")
        np.testing.assert_allclose(fitted["sections"][1]["left"],[-.03,0,-.01])
        np.testing.assert_allclose(fitted["sections"][1]["right"],[.02,0,-.01])
        self.assertTrue(np.isfinite(surface_samples(fitted)).all())

    def test_spindle(self):
        points=[(0,0,0),(0,.1,0),(.02,.04,0),(0,.04,.02),(-.02,.04,0),(0,.04,-.02)]
        faces=[]
        for i in range(4):
            a,b=i+2,(i+1)%4+2
            faces.extend(((0,b,a),(a,b,1)))
        fitted=fit(primitive(points,faces),1e-7)
        self.assertEqual(fitted["kind"],"tube")
        self.assertEqual(fitted["cross_section"],"polygon4")
        np.testing.assert_allclose([s["radius"] for s in fitted["sections"]],[0,.02,0])
        self.assertTrue(np.isfinite(surface_samples(fitted)).all())

    def test_closed_blade(self):
        points=[(0,0,0),(-.03,.04,0),(0,.04,.01),(.02,.04,0),(0,.1,0),(0,.04,-.01)]
        faces=blade_faces([[0]*3,[1,2,3],[4]*3])
        mapping={0:0,1:1,2:5,3:3,4:4}
        faces+= [(mapping[a],mapping[c],mapping[b]) for a,b,c in faces]
        fitted=fit(primitive(points,faces),1e-7)
        self.assertEqual(fitted["kind"],"blade")
        self.assertTrue(fitted["closed"])
        np.testing.assert_allclose(fitted["sections"][1]["underside"]["center"],[0,.04,-.01])
        self.assertTrue(np.isfinite(surface_samples(fitted)).all())

    def test_separate_touching_parts(self):
        p=primitive([(0,0,0),(1,0,0),(0,1,0)]*2,[(0,1,2),(3,4,5)])
        self.assertEqual(len(list(components(p))),2)

if __name__=="__main__":
    unittest.main()
