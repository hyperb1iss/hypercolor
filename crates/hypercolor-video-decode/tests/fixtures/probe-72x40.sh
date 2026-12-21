#!/bin/sh
# Stands in for ffprobe: reports one 72x40 video stream at ten frames a second.
echo '{"streams":[{"width":72,"height":40,"r_frame_rate":"10/1","avg_frame_rate":"10/1","duration":"1.000000"}],"format":{"duration":"1.000000"}}'
